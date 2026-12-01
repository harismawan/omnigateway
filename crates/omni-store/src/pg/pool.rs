//! The bounded connection pool over `tokio-postgres`.
//!
//! - **Bound.** A FIFO-fair `tokio` semaphore holds one permit per
//!   connection the pool may have. A checkout holds a permit from before it
//!   reuses or opens a connection until the connection comes back, and an
//!   idle connection is always matched by a free permit, so open
//!   connections (checked out, being opened, idle) never exceed the bound.
//!   Waiters are served in arrival order.
//! - **Timeouts.** Waiting for a permit is bounded by `wait`, opening a
//!   connection (TCP, TLS, startup) by `create`. A zero `wait` never waits.
//! - **Cancellation.** A checkout dropped while waiting or opening returns
//!   its permit with it; nothing is counted until the checkout succeeds.
//! - **Reuse.** Idle connections are reused oldest-returned first. One the
//!   server or network closed is discarded at checkout and the next idle one
//!   (or a new one) is used instead; no query is spent checking, and the
//!   check (`is_closed`) never waits, so no recycle timeout applies. A
//!   returned connection is not examined: an open transaction is rolled back
//!   by the driver when its guard drops.
//! - **Statements.** Each connection keeps its own `prepare_cached` cache,
//!   which dies with it.
//!
//! The error text a caller can see is the text the pool printed before it
//! was this module: [`WAIT_TIMEOUT`] and [`CREATE_TIMEOUT`] as
//! [`StoreError::Pool`], a failed connect as [`StoreError::Postgres`].

use super::tls;
use crate::error::StoreError;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::ops::Deref;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio_postgres::types::ToSql;
use tokio_postgres::{Error, IsolationLevel, Row, Statement, ToStatement};

/// No permit came free within the wait timeout.
pub const WAIT_TIMEOUT: &str = "Timeout occurred while waiting for a slot to become available";
/// Opening a connection took longer than the connect timeout.
pub const CREATE_TIMEOUT: &str = "Timeout occurred while creating a new object";

/// How the pool opens and bounds its connections.
pub(super) struct Settings {
    pub(super) config: tokio_postgres::Config,
    pub(super) tls: tls::Connector,
    pub(super) max_size: usize,
    pub(super) wait: Duration,
    pub(super) create: Duration,
}

/// A bounded pool of Postgres connections. Cheap to clone.
#[derive(Clone)]
pub(super) struct Pool {
    inner: Arc<Inner>,
}

struct Inner {
    config: tokio_postgres::Config,
    tls: tls::Connector,
    permits: Semaphore,
    idle: Mutex<VecDeque<Connection>>,
    wait: Duration,
    create: Duration,
}

impl Inner {
    fn idle(&self) -> MutexGuard<'_, VecDeque<Connection>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Pool {
    pub(super) fn new(settings: Settings) -> Self {
        Self {
            inner: Arc::new(Inner {
                config: settings.config,
                tls: settings.tls,
                permits: Semaphore::new(settings.max_size),
                idle: Mutex::new(VecDeque::with_capacity(settings.max_size)),
                wait: settings.wait,
                create: settings.create,
            }),
        }
    }

    /// A connection: an idle one that is still open, else a new one.
    pub(super) async fn get(&self) -> Result<PgClient, StoreError> {
        let inner = &self.inner;
        let permit = if inner.wait.is_zero() {
            inner
                .permits
                .try_acquire()
                .map_err(|_| pool_error(WAIT_TIMEOUT))?
        } else {
            tokio::time::timeout(inner.wait, inner.permits.acquire())
                .await
                .map_err(|_| pool_error(WAIT_TIMEOUT))?
                .map_err(|_| pool_error("Pool has been closed"))?
        };
        let conn = loop {
            let reused = inner.idle().pop_front();
            match reused {
                Some(conn) if conn.client.is_closed() => {
                    tracing::warn!("postgres pooled connection closed; discarded");
                }
                Some(conn) => break conn,
                None => break self.open().await?,
            }
        };
        // From here the permit is the checkout's until it drops.
        permit.forget();
        Ok(PgClient {
            conn: Some(conn),
            pool: Arc::downgrade(inner),
        })
    }

    /// Opens a connection, behind one pointer. The connect state (TCP, TLS,
    /// startup) is about 4 KiB; inline, it would be part of every future
    /// that checks out a connection, up to `http::server::handle`'s, which
    /// hyper keeps for each open connection's life. Type-erased, so its code
    /// exists once rather than inside every caller's. Cold: it runs only
    /// when no idle connection is left. One allocation per connection opened.
    #[cold]
    #[inline(never)]
    fn open(&self) -> Pin<Box<dyn Future<Output = Result<Connection, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let inner = &self.inner;
            let connect = inner.config.connect(inner.tls.clone());
            let (client, connection) = tokio::time::timeout(inner.create, connect)
                .await
                .map_err(|_| pool_error(CREATE_TIMEOUT))??;
            let task = tokio::spawn(async move {
                if let Err(e) = connection.await {
                    tracing::warn!(reason = %e, "postgres connection error");
                }
            });
            Ok(Connection {
                client,
                task,
                statements: StatementCache::default(),
            })
        })
    }
}

fn pool_error(message: &str) -> StoreError {
    StoreError::Pool(message.to_owned())
}

/// One open session and the task driving its socket.
struct Connection {
    client: tokio_postgres::Client,
    task: JoinHandle<()>,
    statements: StatementCache,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Closes the socket now rather than when the driver notices.
        self.task.abort();
    }
}

/// A checked-out connection; dropping it returns the connection to the
/// pool. Derefs to the driver's client.
pub struct PgClient {
    conn: Option<Connection>,
    pool: Weak<Inner>,
}

impl std::fmt::Debug for PgClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgClient").finish_non_exhaustive()
    }
}

impl Drop for PgClient {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            return;
        };
        if let Some(pool) = self.pool.upgrade() {
            // Queued before the permit is released, so the waiter it wakes
            // finds it. Pin (`tests/pg_pool.rs`):
            // `a_returned_connection_is_queued_before_its_slot_wakes_a_waiter`.
            pool.idle().push_back(conn);
            pool.permits.add_permits(1);
        }
    }
}

impl PgClient {
    // Only `Drop` takes the connection out.
    fn conn(&self) -> &Connection {
        self.conn
            .as_ref()
            .expect("a checked-out client holds its connection")
    }

    fn conn_mut(&mut self) -> &mut Connection {
        self.conn
            .as_mut()
            .expect("a checked-out client holds its connection")
    }

    /// `prepare`, once per connection and statement text.
    pub async fn prepare_cached(&self, query: &str) -> Result<Statement, Error> {
        let conn = self.conn();
        conn.statements.prepare(&conn.client, query).await
    }

    pub async fn transaction(&mut self) -> Result<Transaction<'_>, Error> {
        let conn = self.conn_mut();
        Ok(Transaction {
            txn: conn.client.transaction().await?,
            statements: &conn.statements,
        })
    }

    pub fn build_transaction(&mut self) -> TransactionBuilder<'_> {
        let conn = self.conn_mut();
        TransactionBuilder {
            builder: conn.client.build_transaction(),
            statements: &conn.statements,
        }
    }
}

impl Deref for PgClient {
    type Target = tokio_postgres::Client;
    fn deref(&self) -> &tokio_postgres::Client {
        &self.conn().client
    }
}

/// A transaction on a pooled connection, sharing its statement cache.
pub struct Transaction<'a> {
    txn: tokio_postgres::Transaction<'a>,
    statements: &'a StatementCache,
}

impl<'a> Transaction<'a> {
    pub async fn prepare_cached(&self, query: &str) -> Result<Statement, Error> {
        self.statements.prepare(self.txn.client(), query).await
    }

    pub async fn commit(self) -> Result<(), Error> {
        self.txn.commit().await
    }

    pub async fn rollback(self) -> Result<(), Error> {
        self.txn.rollback().await
    }
}

impl<'a> Deref for Transaction<'a> {
    type Target = tokio_postgres::Transaction<'a>;
    fn deref(&self) -> &tokio_postgres::Transaction<'a> {
        &self.txn
    }
}

/// [`PgClient::build_transaction`]: isolation and access mode, then `start`.
pub struct TransactionBuilder<'a> {
    builder: tokio_postgres::TransactionBuilder<'a>,
    statements: &'a StatementCache,
}

impl<'a> TransactionBuilder<'a> {
    pub fn isolation_level(self, level: IsolationLevel) -> Self {
        Self {
            builder: self.builder.isolation_level(level),
            ..self
        }
    }

    pub fn read_only(self, read_only: bool) -> Self {
        Self {
            builder: self.builder.read_only(read_only),
            ..self
        }
    }

    pub async fn start(self) -> Result<Transaction<'a>, Error> {
        Ok(Transaction {
            txn: self.builder.start().await?,
            statements: self.statements,
        })
    }
}

/// Prepared statements of one connection, by statement text.
#[derive(Default)]
pub struct StatementCache(Mutex<HashMap<Box<str>, Statement>>);

impl StatementCache {
    fn map(&self) -> MutexGuard<'_, HashMap<Box<str>, Statement>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn prepare(
        &self,
        client: &tokio_postgres::Client,
        query: &str,
    ) -> Result<Statement, Error> {
        let hit = self.map().get(query).cloned();
        if let Some(statement) = hit {
            return Ok(statement);
        }
        let statement = client.prepare(query).await?;
        // Two concurrent misses both prepare; the first one stored is kept.
        Ok(self.map().entry(query.into()).or_insert(statement).clone())
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::PgClient {}
    impl Sealed for super::Transaction<'_> {}
}

/// What the query helpers need from a pooled connection or from a
/// transaction on one: its driver client and its statement cache. Every
/// statement runs on that client; a transaction is the same session.
/// Sealed: implemented for [`PgClient`] and [`Transaction`] only.
pub trait GenericClient: Sync + sealed::Sealed {
    #[doc(hidden)]
    fn driver(&self) -> &tokio_postgres::Client;
    #[doc(hidden)]
    fn statements(&self) -> &StatementCache;

    fn prepare_cached(&self, query: &str) -> impl Future<Output = Result<Statement, Error>> + Send {
        self.statements().prepare(self.driver(), query)
    }

    fn execute<T>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> impl Future<Output = Result<u64, Error>> + Send
    where
        T: ?Sized + ToStatement + Sync,
    {
        self.driver().execute(statement, params)
    }

    fn query<T>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send
    where
        T: ?Sized + ToStatement + Sync,
    {
        self.driver().query(statement, params)
    }

    fn query_one<T>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> impl Future<Output = Result<Row, Error>> + Send
    where
        T: ?Sized + ToStatement + Sync,
    {
        self.driver().query_one(statement, params)
    }

    fn query_opt<T>(
        &self,
        statement: &T,
        params: &[&(dyn ToSql + Sync)],
    ) -> impl Future<Output = Result<Option<Row>, Error>> + Send
    where
        T: ?Sized + ToStatement + Sync,
    {
        self.driver().query_opt(statement, params)
    }
}

impl GenericClient for PgClient {
    fn driver(&self) -> &tokio_postgres::Client {
        &self.conn().client
    }
    fn statements(&self) -> &StatementCache {
        &self.conn().statements
    }
}

impl GenericClient for Transaction<'_> {
    fn driver(&self) -> &tokio_postgres::Client {
        self.txn.client()
    }
    fn statements(&self) -> &StatementCache {
        self.statements
    }
}

#[cfg(test)]
mod tests {
    use super::{Pool, Settings, tls};
    use std::time::Duration;

    /// A checkout's future is part of every future that awaits one (the
    /// admin routes', and through them each connection's in the gateway),
    /// so opening a connection, which may never happen, stays out of it.
    #[test]
    fn a_checkout_future_leaves_the_connect_state_on_the_heap() {
        let pool = Pool::new(Settings {
            config: tokio_postgres::Config::new(),
            tls: tls::Connector::new(),
            max_size: 1,
            wait: Duration::from_secs(1),
            create: Duration::from_secs(1),
        });
        let checkout = pool.get();
        let bytes = std::mem::size_of_val(&checkout);
        eprintln!("Pool::get state machine bytes={bytes}");
        // 288 with the connect behind a pointer, 4448 with it inline.
        assert!(bytes <= 1024, "Pool::get future is {bytes} bytes");
    }
}
