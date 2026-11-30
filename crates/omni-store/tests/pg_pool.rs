//! The Postgres pool (`src/pg/pool.rs`) against a real server: the bound
//! holds under concurrent load, a full pool refuses after the wait timeout
//! with the pool's message, waiters are served in arrival order, idle
//! connections are reused oldest-returned first, a closed connection is
//! discarded at checkout and replaced, a checkout that is cancelled or
//! fails while waiting or opening gives its slot back, a return queues the
//! connection before it wakes a waiter, a panicking holder gives its slot
//! back, a transaction dropped uncommitted or mid-query leaves no
//! transaction open, and `prepare_cached` prepares once per connection.
//!
//! The opening cases go through [`Gate`], a TCP pass-through that can hold
//! or refuse new connections.

mod common;

use common::pg::{TestDb, base_url, connect};
use omni_store::StoreError;
use omni_store::pg::{CREATE_TIMEOUT, GenericClient, PgClient, PgConfig, PgStore, WAIT_TIMEOUT};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio_postgres::error::SqlState;

const PASS: u8 = 0;
const HOLD: u8 = 1;
const REFUSE: u8 = 2;

/// New connections are forwarded (`PASS`), held unanswered until the mode
/// changes (`HOLD`), or accepted and closed (`REFUSE`).
struct Gate {
    port: u16,
    mode: Arc<AtomicU8>,
    accept: tokio::task::JoinHandle<()>,
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

impl Gate {
    async fn start(upstream: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let mode = Arc::new(AtomicU8::new(PASS));
        let m = Arc::clone(&mode);
        let accept = tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let m = Arc::clone(&m);
                let upstream = upstream.clone();
                tokio::spawn(async move {
                    while m.load(Ordering::SeqCst) == HOLD {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    if m.load(Ordering::SeqCst) == REFUSE {
                        return;
                    }
                    if let Ok(mut server) = TcpStream::connect(&upstream).await {
                        tokio::io::copy_bidirectional(&mut client, &mut server)
                            .await
                            .ok();
                    }
                });
            }
        });
        Self { port, mode, accept }
    }

    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }

    fn url(&self, url: &str) -> String {
        let (head, rest) = url.split_once('@').expect("url with credentials");
        let (_, tail) = rest.split_once('/').expect("url with a database");
        format!("{head}@127.0.0.1:{}/{tail}", self.port)
    }
}

fn upstream(url: &str) -> String {
    let rest = url.split_once('@').expect("credentials").1;
    rest.split_once('/').expect("database").0.to_owned()
}

fn config(url: &str, max: usize, wait_ms: u64) -> PgConfig {
    PgConfig {
        max_connections: max,
        wait_timeout: Duration::from_millis(wait_ms),
        ..PgConfig::new(url)
    }
}

async fn pid(c: &PgClient) -> i32 {
    c.query_one("SELECT pg_backend_pid()", &[])
        .await
        .expect("backend pid")
        .get(0)
}

/// The wait and connect timeouts the timing cases configure.
const TIMEOUT: Duration = Duration::from_millis(500);

/// `took` is one [`TIMEOUT`]: never less (a tokio timer rounds its deadline
/// up, and it starts after `Instant::now()` was read), and under 1.8 times
/// it. The upper bound kills a timeout applied twice (1000 ms) while leaving
/// 400 ms for a late timer wake and a starved worker on a loaded host; the
/// only work inside the measured span is a permit check, an empty idle
/// queue and a TCP accept through the gate, each well under a millisecond.
fn assert_took_the_timeout(took: Duration) {
    assert!(took >= TIMEOUT, "fired early: {took:?}");
    assert!(took < TIMEOUT.mul_f64(1.8), "fired late: {took:?}");
}

fn pool_message(e: StoreError) -> String {
    match e {
        StoreError::Pool(message) => message,
        other => panic!("expected a pool error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_checkouts_never_open_more_than_the_bound() {
    let Some(base) = base_url("pool_bound") else {
        return;
    };
    let db = TestDb::create(&base, "pool_bound").await;
    let app = format!("omni_pool_bound_{}", std::process::id());
    let url = format!("{}?application_name={app}", db.url);
    let pg = PgStore::open(config(&url, 3, 10_000), 0)
        .await
        .expect("open");
    let admin = connect(&base).await;
    let count = || async {
        admin
            .query_one(
                "SELECT count(*) FROM pg_stat_activity WHERE application_name = $1",
                &[&app],
            )
            .await
            .expect("count")
            .get::<_, i64>(0)
    };
    // The migration session is gone before the load starts.
    let deadline = Instant::now() + Duration::from_secs(5);
    while count().await != 0 {
        assert!(Instant::now() < deadline, "migration session lingers");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<_> = (0..24)
        .map(|_| {
            let (pg, active, peak) = (pg.clone(), Arc::clone(&active), Arc::clone(&peak));
            tokio::spawn(async move {
                let c = pg.client().await.expect("checkout");
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                let pid = pid(&c).await;
                c.batch_execute("SELECT pg_sleep(0.03)")
                    .await
                    .expect("work");
                active.fetch_sub(1, Ordering::SeqCst);
                pid
            })
        })
        .collect();
    let mut server_peak = 0;
    let mut pids = std::collections::BTreeSet::new();
    for task in tasks {
        while !task.is_finished() {
            server_peak = server_peak.max(count().await);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        pids.insert(task.await.expect("task"));
    }
    assert_eq!(
        peak.load(Ordering::SeqCst),
        3,
        "the bound is reached, never passed"
    );
    assert!(server_peak <= 3, "server saw {server_peak} sessions");
    assert_eq!(
        pids.len(),
        3,
        "connections are reused, never opened past the bound: {pids:?}"
    );
}

#[tokio::test]
async fn a_full_pool_refuses_after_the_wait_timeout_then_reuses() {
    let Some(base) = base_url("pool_wait") else {
        return;
    };
    let db = TestDb::create(&base, "pool_wait").await;
    let pg = PgStore::open(config(&db.url, 2, TIMEOUT.as_millis() as u64), 0)
        .await
        .expect("open");
    let a = pg.client().await.expect("first");
    let b = pg.client().await.expect("second");
    let start = Instant::now();
    let refused = pg.client().await.expect_err("the pool is full");
    let waited = start.elapsed();
    assert_eq!(
        refused.to_string(),
        "postgres pool: Timeout occurred while waiting for a slot to become available"
    );
    assert_eq!(pool_message(refused), WAIT_TIMEOUT);
    assert_took_the_timeout(waited);
    let freed = pid(&a).await;
    drop(a);
    let c = tokio::time::timeout(Duration::from_millis(100), pg.client())
        .await
        .expect("a returned connection is handed out at once")
        .expect("checkout");
    assert_eq!(pid(&c).await, freed);
    drop(b);
}

#[tokio::test]
async fn idle_connections_are_reused_oldest_returned_first() {
    let Some(base) = base_url("pool_fifo") else {
        return;
    };
    let db = TestDb::create(&base, "pool_fifo").await;
    let pg = PgStore::open(config(&db.url, 3, 1_000), 0)
        .await
        .expect("open");
    let (a, b, c) = (
        pg.client().await.expect("a"),
        pg.client().await.expect("b"),
        pg.client().await.expect("c"),
    );
    let (pa, pb, pc) = (pid(&a).await, pid(&b).await, pid(&c).await);
    drop(b);
    drop(a);
    drop(c);
    let first = pg.client().await.expect("first");
    let second = pg.client().await.expect("second");
    let third = pg.client().await.expect("third");
    assert_eq!(
        [pid(&first).await, pid(&second).await, pid(&third).await],
        [pb, pa, pc]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waiters_are_served_in_arrival_order() {
    let Some(base) = base_url("pool_fair") else {
        return;
    };
    let db = TestDb::create(&base, "pool_fair").await;
    let pg = PgStore::open(config(&db.url, 1, 10_000), 0)
        .await
        .expect("open");
    let held = pg.client().await.expect("held");
    let order = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut waiters = Vec::new();
    for i in 0..6 {
        let (pg, order) = (pg.clone(), Arc::clone(&order));
        waiters.push(tokio::spawn(async move {
            let c = pg.client().await.expect("waiter");
            order.lock().expect("order").push(i);
            tokio::time::sleep(Duration::from_millis(10)).await;
            drop(c);
        }));
        // Each waiter is queued before the next arrives.
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    drop(held);
    for w in waiters {
        w.await.expect("waiter task");
    }
    assert_eq!(*order.lock().expect("order"), vec![0, 1, 2, 3, 4, 5]);
}

#[tokio::test]
async fn a_closed_connection_is_discarded_and_replaced_at_checkout() {
    let Some(base) = base_url("pool_closed") else {
        return;
    };
    let db = TestDb::create(&base, "pool_closed").await;
    let pg = PgStore::open(config(&db.url, 1, 1_000), 0)
        .await
        .expect("open");
    let c = pg.client().await.expect("first");
    // A statement cached on the connection that is about to die.
    let stmt = c
        .prepare_cached("SELECT pg_backend_pid()")
        .await
        .expect("prepare");
    let old: i32 = c.query_one(&stmt, &[]).await.expect("pid").get(0);
    drop(c);
    let admin = connect(&base).await;
    let killed: bool = admin
        .query_one("SELECT pg_terminate_backend($1)", &[&old])
        .await
        .expect("terminate")
        .get(0);
    assert!(killed);
    // The idle connection's driver task sees the session end.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let c = pg.client().await.expect("replacement");
    // The replacement prepares on its own session, not with the dead one's
    // statement names.
    let stmt = c
        .prepare_cached("SELECT pg_backend_pid()")
        .await
        .expect("prepare");
    let new: i32 = c
        .query_one(&stmt, &[])
        .await
        .expect("a live session")
        .get(0);
    assert_ne!(new, old);
    drop(c);
    // Still one slot, and it is free.
    let again = pg.client().await.expect("again");
    assert_eq!(pid(&again).await, new);
}

#[tokio::test]
async fn a_checkout_cancelled_while_waiting_frees_nothing_it_never_held() {
    let Some(base) = base_url("pool_cancel_wait") else {
        return;
    };
    let db = TestDb::create(&base, "pool_cancel_wait").await;
    let pg = PgStore::open(config(&db.url, 1, 10_000), 0)
        .await
        .expect("open");
    let held = pg.client().await.expect("held");
    for _ in 0..3 {
        assert!(
            tokio::time::timeout(Duration::from_millis(50), pg.client())
                .await
                .is_err(),
            "the only slot is held"
        );
    }
    drop(held);
    let c = tokio::time::timeout(Duration::from_millis(200), pg.client())
        .await
        .expect("cancelled waiters took no slot")
        .expect("checkout");
    // And they did not add one: the pool is still one connection wide.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), pg.client())
            .await
            .is_err()
    );
    drop(c);
}

#[tokio::test]
async fn a_checkout_cancelled_or_failing_while_opening_gives_its_slot_back() {
    let Some(base) = base_url("pool_cancel_open") else {
        return;
    };
    let db = TestDb::create(&base, "pool_cancel_open").await;
    let gate = Gate::start(upstream(&db.url)).await;
    let mut cfg = config(&gate.url(&db.url), 1, 500);
    cfg.connect_timeout = TIMEOUT;
    // Migrations open their own session through the gate, then the pool is
    // empty: the next checkout opens.
    let pg = PgStore::open(cfg, 0).await.expect("open");

    // Cancelled mid-open, holding the only slot.
    gate.set(HOLD);
    assert!(
        tokio::time::timeout(Duration::from_millis(150), pg.client())
            .await
            .is_err()
    );
    gate.set(PASS);
    let c = pg
        .client()
        .await
        .expect("the cancelled open gave the slot back");
    drop(c);

    // An open that outlives the connect timeout: the pool's message. The
    // idle connection would be reused first, so its session ends first.
    let idle = pg.client().await.expect("idle");
    idle.batch_execute("SELECT pg_terminate_backend(pg_backend_pid())")
        .await
        .ok();
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(idle);
    gate.set(HOLD);
    let start = Instant::now();
    let slow = pg
        .client()
        .await
        .expect_err("held past the connect timeout");
    let took = start.elapsed();
    assert_eq!(pool_message(slow), CREATE_TIMEOUT);
    assert_took_the_timeout(took);

    // A refused open: the driver's error, and the slot comes back.
    gate.set(REFUSE);
    match pg.client().await {
        Err(StoreError::Postgres(_)) => {}
        other => panic!("expected the connect error, got {other:?}"),
    }
    gate.set(PASS);
    let c = pg
        .client()
        .await
        .expect("failed opens gave their slots back");
    assert!(pid(&c).await > 0);
}

/// Load: returns racing checkouts on other threads never leave more sessions
/// open than the bound. It does not pin the order of the two steps of a
/// return (queue the connection, then release the slot): the window between
/// them is a few instructions, which scheduling almost never hits, so the
/// swap survives here.
/// `a_returned_connection_is_queued_before_its_slot_wakes_a_waiter` pins it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_bound_holds_while_returns_race_checkouts() {
    let Some(base) = base_url("pool_race") else {
        return;
    };
    let db = TestDb::create(&base, "pool_race").await;
    let app = format!("omni_pool_race_{}", std::process::id());
    let url = format!("{}?application_name={app}", db.url);
    let pg = PgStore::open(config(&url, 2, 10_000), 0)
        .await
        .expect("open");
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let pg = pg.clone();
            tokio::spawn(async move {
                for _ in 0..400 {
                    let c = pg.client().await.expect("checkout");
                    tokio::task::yield_now().await;
                    drop(c);
                }
            })
        })
        .collect();
    for t in tasks {
        t.await.expect("task");
    }
    let admin = connect(&base).await;
    let sessions: i64 = admin
        .query_one(
            "SELECT count(*) FROM pg_stat_activity WHERE application_name = $1",
            &[&app],
        )
        .await
        .expect("count")
        .get(0);
    assert!(sessions <= 2, "{sessions} sessions open for a pool of 2");
}

/// Sessions the server holds under `application_name = app`.
async fn sessions(admin: &tokio_postgres::Client, app: &str) -> i64 {
    admin
        .query_one(
            "SELECT count(*) FROM pg_stat_activity WHERE application_name = $1",
            &[&app],
        )
        .await
        .expect("count")
        .get(0)
}

/// Waits for the migration session of a pool opened as `app` to end.
async fn migration_session_gone(admin: &tokio_postgres::Client, app: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while sessions(admin, app).await != 0 {
        assert!(Instant::now() < deadline, "migration session lingers");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

type Checkout = Pin<Box<dyn Future<Output = Result<PgClient, StoreError>> + Send>>;

/// The waker of a parked checkout that polls the checkout itself, once,
/// from inside its first wake. The semaphore wakes a waiter synchronously
/// within `add_permits`, so that poll runs inside `PgClient::drop`, between
/// whatever the return did before releasing the slot and whatever it does
/// after.
struct PollOnWake {
    checkout: Mutex<Option<Checkout>>,
    done: Mutex<Option<Result<PgClient, StoreError>>>,
    woken: AtomicBool,
}

impl Wake for PollOnWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if self.woken.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut slot = self
            .checkout
            .try_lock()
            .expect("woken while the test polls it");
        let Some(checkout) = slot.as_mut() else {
            return;
        };
        if let Poll::Ready(done) = checkout
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            *slot = None;
            *self.done.lock().expect("done") = Some(done);
        }
    }
}

/// A return queues the connection before it releases the slot, so the
/// waiter that slot wakes finds the connection instead of opening another
/// past the bound. Deterministic: the waiter is polled inside the wake, that
/// is between the two steps of the return, with no scheduling involved.
/// Released first, the woken checkout finds the queue empty and opens a
/// second session for a pool of one.
#[tokio::test]
async fn a_returned_connection_is_queued_before_its_slot_wakes_a_waiter() {
    let Some(base) = base_url("pool_return_order") else {
        return;
    };
    let db = TestDb::create(&base, "pool_return_order").await;
    let app = format!("omni_pool_return_order_{}", std::process::id());
    let url = format!("{}?application_name={app}", db.url);
    let pg = PgStore::open(config(&url, 1, 10_000), 0)
        .await
        .expect("open");
    let admin = connect(&base).await;
    migration_session_gone(&admin, &app).await;
    let held = pg.client().await.expect("held");
    let freed = pid(&held).await;

    let pg2 = pg.clone();
    let waiter = Arc::new(PollOnWake {
        checkout: Mutex::new(Some(Box::pin(async move { pg2.client().await }))),
        done: Mutex::new(None),
        woken: AtomicBool::new(false),
    });
    // Parked on the semaphore with the waker above.
    let parked = waiter
        .checkout
        .lock()
        .expect("checkout")
        .as_mut()
        .expect("not yet polled")
        .as_mut()
        .poll(&mut Context::from_waker(&Waker::from(Arc::clone(&waiter))));
    assert!(parked.is_pending(), "the only slot is held");

    drop(held);
    assert!(
        waiter.woken.load(Ordering::SeqCst),
        "the return woke the waiter"
    );
    let in_wake = waiter.done.lock().expect("done").take();
    let finished_in_wake = in_wake.is_some();
    let c = match in_wake {
        Some(done) => done,
        None => {
            std::future::poll_fn(|cx| {
                waiter
                    .checkout
                    .lock()
                    .expect("checkout")
                    .as_mut()
                    .expect("still pending")
                    .as_mut()
                    .poll(cx)
            })
            .await
        }
    }
    .expect("checkout");
    assert_eq!(
        pid(&c).await,
        freed,
        "the woken checkout reused the returned connection"
    );
    assert_eq!(sessions(&admin, &app).await, 1, "a pool of one");
    assert!(
        finished_in_wake,
        "the returned connection was queued when the waiter woke"
    );
}

/// `SAVEPOINT` outside a transaction block is SQLSTATE 25P01: the
/// connection is not inside a transaction.
async fn assert_outside_a_transaction(c: &PgClient) {
    let e = c
        .batch_execute("SAVEPOINT pool_probe")
        .await
        .expect_err("SAVEPOINT outside a transaction block");
    assert_eq!(
        e.code(),
        Some(&SqlState::NO_ACTIVE_SQL_TRANSACTION),
        "{e:?}"
    );
}

async fn rows(c: &PgClient, table: &str) -> i64 {
    c.query_one(&format!("SELECT count(*) FROM {table}"), &[])
        .await
        .expect("count")
        .get(0)
}

/// A task that panics while holding a client, or a transaction on one,
/// gives the slot back as it unwinds, and the transaction's writes are
/// rolled back. A pool of one with a 1 s wait: a lost slot is a refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_that_panics_holding_a_client_or_a_transaction_returns_its_slot() {
    let Some(base) = base_url("pool_panic") else {
        return;
    };
    let db = TestDb::create(&base, "pool_panic").await;
    let pg = PgStore::open(config(&db.url, 1, 1_000), 0)
        .await
        .expect("open");
    let c = pg.client().await.expect("setup");
    c.batch_execute("CREATE TABLE pool_panic (n int)")
        .await
        .expect("table");
    let session = pid(&c).await;
    drop(c);

    let pg2 = pg.clone();
    let task = tokio::spawn(async move {
        let c = pg2.client().await.expect("checkout");
        assert!(pid(&c).await > 0);
        panic!("deliberate: panics holding a client");
    });
    assert!(task.await.expect_err("the task panicked").is_panic());
    let c = pg
        .client()
        .await
        .expect("the client's slot came back while unwinding");
    assert_eq!(pid(&c).await, session, "and its connection with it");
    drop(c);

    let pg2 = pg.clone();
    let task = tokio::spawn(async move {
        let mut c = pg2.client().await.expect("checkout");
        let t = c.transaction().await.expect("begin");
        t.execute("INSERT INTO pool_panic VALUES (1)", &[])
            .await
            .expect("insert");
        panic!("deliberate: panics holding a transaction");
    });
    assert!(task.await.expect_err("the task panicked").is_panic());
    let c = pg
        .client()
        .await
        .expect("the transaction's slot came back while unwinding");
    assert_eq!(pid(&c).await, session, "the same session, reused");
    assert_outside_a_transaction(&c).await;
    assert_eq!(rows(&c, "pool_panic").await, 0, "the insert rolled back");
}

/// A pool of one on a fresh database with table `pool_txn_drop`, its
/// session's pid, and an admin client on the same database.
async fn one_session_with_a_table(
    base: &str,
    hint: &str,
) -> (TestDb, PgStore, i32, tokio_postgres::Client) {
    let db = TestDb::create(base, hint).await;
    let pg = PgStore::open(config(&db.url, 1, 2_000), 0)
        .await
        .expect("open");
    let c = pg.client().await.expect("setup");
    c.batch_execute("CREATE TABLE pool_txn_drop (n int)")
        .await
        .expect("table");
    let session = pid(&c).await;
    drop(c);
    let admin = connect(&db.url).await;
    (db, pg, session, admin)
}

/// A transaction dropped without commit or rollback hands the connection
/// back outside any transaction: the next checkout reuses the session and
/// the writes are gone.
#[tokio::test]
async fn a_transaction_dropped_without_commit_leaves_no_transaction_open() {
    let Some(base) = base_url("pool_txn_drop") else {
        return;
    };
    let (_db, pg, session, _admin) = one_session_with_a_table(&base, "pool_txn_drop").await;
    let mut c = pg.client().await.expect("checkout");
    let t = c.transaction().await.expect("begin");
    t.execute("INSERT INTO pool_txn_drop VALUES (1)", &[])
        .await
        .expect("insert");
    drop(t);
    drop(c);
    let c = pg.client().await.expect("reuse");
    assert_eq!(pid(&c).await, session, "the same session, reused");
    assert_outside_a_transaction(&c).await;
    assert_eq!(rows(&c, "pool_txn_drop").await, 0, "the insert rolled back");
}

/// A transaction dropped while a query on it runs on the server hands the
/// connection back outside any transaction, and the next checkout's
/// statements are answered with their own replies, not the dropped one's.
#[tokio::test]
async fn a_query_dropped_mid_flight_in_a_transaction_leaves_no_transaction_open() {
    let Some(base) = base_url("pool_query_drop") else {
        return;
    };
    let (_db, pg, session, admin) = one_session_with_a_table(&base, "pool_query_drop").await;
    let mut c = pg.client().await.expect("checkout");
    let t = c.transaction().await.expect("begin");
    t.execute("INSERT INTO pool_txn_drop VALUES (2)", &[])
        .await
        .expect("insert");
    let sleep = t
        .prepare("SELECT pg_sleep(0.5)::text")
        .await
        .expect("prepare");
    let mut query = Box::pin(t.query(&sleep, &[]));
    // The first poll sends the statement; the reply is 500 ms away.
    let first = std::future::poll_fn(|cx| Poll::Ready(query.as_mut().poll(cx))).await;
    assert!(first.is_pending());
    // Running on the server before it is dropped.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let running: i64 = admin
            .query_one(
                "SELECT count(*) FROM pg_stat_activity
                  WHERE pid = $1 AND state = 'active' AND query LIKE 'SELECT pg_sleep%'",
                &[&session],
            )
            .await
            .expect("activity")
            .get(0);
        if running == 1 {
            break;
        }
        assert!(Instant::now() < deadline, "the query never started");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(query);
    drop(t);
    drop(c);
    let c = pg.client().await.expect("reuse after a dropped query");
    assert_eq!(pid(&c).await, session, "the same session, reused");
    assert_outside_a_transaction(&c).await;
    assert_eq!(rows(&c, "pool_txn_drop").await, 0, "the insert rolled back");
    let one: i32 = c.query_one("SELECT 1", &[]).await.expect("one").get(0);
    assert_eq!(one, 1, "replies are not crossed with the dropped query's");
}

/// `prepare_cached` prepares a statement text once per connection: a hit,
/// on the client, through `GenericClient` or on a transaction, never
/// reaches the server. Shown by dropping the table the statement reads:
/// a second prepare would fail with 42P01.
#[tokio::test]
async fn prepare_cached_prepares_once_per_connection() {
    let Some(base) = base_url("pool_stmt_cache") else {
        return;
    };
    let db = TestDb::create(&base, "pool_stmt_cache").await;
    let pg = PgStore::open(config(&db.url, 1, 1_000), 0)
        .await
        .expect("open");
    let mut c = pg.client().await.expect("checkout");
    c.batch_execute("CREATE TABLE pool_stmt (n int)")
        .await
        .expect("table");
    const TEXT: &str = "SELECT n FROM pool_stmt";
    async fn count(c: &PgClient) -> i64 {
        c.query_one(
            "SELECT count(*) FROM pg_prepared_statements WHERE statement = $1",
            &[&TEXT],
        )
        .await
        .expect("prepared statements")
        .get(0)
    }
    c.prepare_cached(TEXT).await.expect("prepare");
    assert_eq!(count(&c).await, 1);
    c.batch_execute("DROP TABLE pool_stmt").await.expect("drop");
    c.prepare_cached(TEXT).await.expect("a hit on the client");
    GenericClient::prepare_cached(&c, TEXT)
        .await
        .expect("a hit through GenericClient");
    {
        let t = c.transaction().await.expect("begin");
        t.prepare_cached(TEXT)
            .await
            .expect("a hit on a transaction");
        t.rollback().await.expect("rollback");
    }
    assert_eq!(count(&c).await, 1, "still the one server-side statement");
}
