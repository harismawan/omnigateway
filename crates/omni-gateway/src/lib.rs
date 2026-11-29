//! The `omnigateway` binary's library: boot, the HTTP server, dispatch,
//! egress, cancellation and shutdown.
//!
//! Boot order: configuration, the store (migrated), a heartbeat and the
//! pending-row sweep, the snapshot, the writer and limiter, then listen.
//! SIGTERM/SIGINT stop accepting, let connections drain up to the 5 s
//! deadline, flush the writer, and exit 0. A second signal exits 1.

pub mod api;
pub mod http;
pub mod inference;
pub mod oauth;
pub mod observability;
pub mod push;
pub mod runtime;

use std::sync::Arc;
use std::time::Duration;

use hyper_util::rt::TokioIo;
use omni_gateway_core::config::Config;
use omni_gateway_core::ratelimit::RateLimiter;
use omni_gateway_core::snapshot::{MissConfig, MissResolver, SnapshotHolder};
use omni_store::SqliteStore;
use omni_store::writer::WriterConfig;
use tokio::net::TcpListener;

/// `STOP_DEADLINE_MS`.
pub const STOP_DEADLINE: Duration = Duration::from_secs(5);
/// `KEEPALIVE_MS`.
pub const KEEPALIVE: Duration = Duration::from_secs(10);

/// Pre-seeds every limited key in the snapshot: at once (the boot
/// snapshot, and anything a refresh swapped in before this task started),
/// then on every snapshot swap for each key that is new or whose limits
/// changed. Keys are diffed by (id, limits), so a key that gains limits is
/// seeded too. `preseed` is idempotent; the diff only keeps the queue quiet.
pub fn spawn_preseeder(
    holder: Arc<SnapshotHolder>,
    limiter: Arc<RateLimiter>,
    interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut seen: std::collections::HashMap<String, serde_json::Value> =
            std::collections::HashMap::new();
        // `None`: nothing seen yet, so the first pass covers the current snapshot.
        let mut generation: Option<u64> = None;
        let mut tick = tokio::time::interval(interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            // Read the generation before the snapshot: a swap between the two
            // is seen again on the next tick, never missed.
            let now_gen = holder.generation();
            if generation == Some(now_gen) {
                continue;
            }
            generation = Some(now_gen);
            let snap = holder.load();
            let mut current = std::collections::HashMap::with_capacity(snap.keys_by_hash.len());
            for k in snap.keys() {
                let limits = k
                    .limits
                    .as_ref()
                    // Well-formed view on purpose: a lone-surrogate override
                    // is never seeded (its subject is never built).
                    .map_or(
                        serde_json::Value::Null,
                        omni_store::LimitConfig::to_json_well_formed,
                    );
                if seen.get(&k.id) != Some(&limits)
                    && let Some(l) = &k.limits
                    && !l.is_unlimited()
                {
                    #[allow(clippy::cast_precision_loss)]
                    limiter.preseed(&k.id, l, runtime::clock::now_ms() as f64);
                }
                current.insert(k.id.clone(), limits);
            }
            seen = current;
        }
    })
}

/// The default dashboard directory: the first of `<exe dir>/public` and the
/// checkout's `apps/dashboard/dist` that exists, else the latter.
fn default_static_dir() -> String {
    static_dir_for(std::env::current_exe().ok())
}

fn static_dir_for(exe: Option<std::path::PathBuf>) -> String {
    let exe_dir = exe
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let mut candidates = Vec::new();
    if let Some(d) = &exe_dir {
        candidates.push(d.join("public"));
        // `target/<profile>/omnigateway` in a checkout.
        candidates.push(d.join("../../apps/dashboard/dist"));
    }
    candidates
        .iter()
        .find(|p| p.exists())
        .or(candidates.last())
        .map(|p| {
            std::path::absolute(p)
                .unwrap_or_else(|_| p.clone())
                .to_string_lossy()
                .into_owned()
        })
        .unwrap_or_else(|| "public".to_owned())
}

/// Plugins are not run by this release (spec, non-goals). Each directory
/// under `<root>/plugins` (sorted order; `root` is `OMNI_ROOT`, else the
/// database's directory) gets one `warn`; then the `plugins resolved` line
/// with the count actually loaded, zero.
pub fn warn_plugins(root: Option<&str>, database_path: &str) {
    let root = root.map_or_else(
        || {
            std::path::Path::new(database_path)
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default()
        },
        std::path::PathBuf::from,
    );
    let dir = std::path::absolute(root.join("plugins")).unwrap_or_else(|_| root.join("plugins"));
    let mut ids: Vec<String> = std::fs::read_dir(&dir)
        .map(|it| {
            it.filter_map(Result::ok)
                // A symlink is not followed.
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    for id in &ids {
        tracing::warn!(plugin = %id, reason = "plugins are not supported in this release",
            "plugin skipped");
    }
    tracing::info!(count = 0, path = %dir.display(), "plugins resolved");
}

/// A running gateway: the bound address and a way to stop it.
pub struct Running {
    pub addr: std::net::SocketAddr,
    stop: tokio::sync::watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<(), String>>,
    #[cfg(test)]
    app: Arc<http::server::App>,
    #[cfg(test)]
    snapshot_refresh: (tokio::task::AbortHandle, Option<tokio::task::AbortHandle>),
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Running")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl Running {
    /// Starts a graceful shutdown.
    pub fn shutdown(&self) {
        self.stop.send_replace(true);
    }

    /// Waits for the server to finish draining and the writer to flush.
    pub async fn wait(mut self) -> Result<(), String> {
        self.wait_for_stop().await
    }

    /// Observe HTTP-initiated completion while retaining the signal stop handle.
    /// Cancellation safe; do not call again after it returns.
    pub async fn wait_for_stop(&mut self) -> Result<(), String> {
        (&mut self.task)
            .await
            .map_err(|e| format!("gateway task failed: {e}"))?
    }
}

/// What a test may override at boot.
#[derive(Debug, Clone)]
pub struct Options {
    pub keepalive: Duration,
    pub stop_deadline: Duration,
    /// The idle timeout (255 s by default): how long a request's headers may
    /// take, how long a keep-alive connection may sit between requests, and
    /// how long the request body may go without a byte. Also bounds socket
    /// inactivity during responses, except the three inference POST routes
    /// (their per-request timeout is disabled). There is no total body
    /// deadline.
    pub idle_timeout: Duration,
    /// `OMNI_BENCH=1`: serve `POST /__omni/bench/flush`, the bench harness's
    /// writer barrier. Off by default; a bench-only route, never for
    /// production: it makes the caller wait on the database.
    pub bench_endpoints: bool,
    /// The barrier's server-side deadline (30 s); tests shorten it.
    pub bench_flush_timeout: Duration,
    /// The writer's queue capacity, if not [`WriterConfig`]'s default; tests
    /// shrink it.
    pub writer_capacity: Option<usize>,
    /// Startup seed installation bound; includes all limited boot subjects.
    pub boot_seed_timeout: Duration,
    /// Deterministic seed scheduling delay for embedded/test startup probes.
    pub seed_delay: Duration,
    /// `VERSION` (`omni_build_info`); see [`observability::telemetry::version`].
    pub version: String,
    /// `OMNI_ROOT`, where `plugins/` lives (else the database's directory).
    pub root: Option<String>,
    /// Injectable environment/probe/command effects for lifecycle routes.
    pub lifecycle: runtime::lifecycle::Lifecycle,
}

/// The default idle timeout: 255 s.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(255);

impl Default for Options {
    fn default() -> Self {
        Self {
            keepalive: KEEPALIVE,
            stop_deadline: STOP_DEADLINE,
            idle_timeout: IDLE_TIMEOUT,
            bench_endpoints: false,
            bench_flush_timeout: Duration::from_secs(30),
            writer_capacity: None,
            boot_seed_timeout: Duration::from_secs(30),
            seed_delay: Duration::ZERO,
            version: "0.0.0-dev".to_owned(),
            root: None,
            lifecycle: runtime::lifecycle::Lifecycle::default(),
        }
    }
}

/// The HTTP/1 server configuration every connection is served with.
/// The transport timer bounds slow heads and keep-alive waits, retaining the
/// last inference request's exemption until an ordinary request is routed.
///
/// hyper's own `date` header is off: the wire contract carries one on every
/// response but a HEAD's, so [`http::server::handle`] stamps it (see `http::server::stamp_date`).
pub fn http1_builder(_idle: Duration) -> hyper::server::conn::http1::Builder {
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder.timer(hyper_util::rt::TokioTimer::new());
    // The transport timer also covers headers. Hyper's independent header
    // deadline would close a completed inference connection even while exempt.
    builder.header_read_timeout(None);
    builder.auto_date_header(false);
    builder
}

async fn open_sqlite(path: &std::path::Path, offset: i64) -> Result<SqliteStore, String> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || SqliteStore::open(path, offset).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

/// Boots the gateway inside the current runtime and starts serving.
#[allow(clippy::too_many_lines)]
pub async fn start(config: Config, options: Options) -> Result<Running, String> {
    runtime::clock::init_request_ids()?;
    let now = runtime::clock::now_ms();
    let node_id = runtime::clock::uuid_v4();
    // PBKDF2 at 210 000 rounds is most of boot (~24 ms in release) and is a
    // storage contract, so it is not shortened: it runs on its own blocking
    // thread while the store opens, migrates and sweeps, which need no key.
    omni_providers::anthropic::profile::initialize();
    omni_providers::openai::initialize();
    omni_providers::antigravity::profile::initialize();
    omni_providers::kimi::profile::initialize();
    omni_providers::kilo::profile::initialize();
    omni_providers::grok::profile::initialize();
    omni_providers::muse::profile::initialize();
    omni_providers::qoder::profile::initialize();
    let kdf = {
        let secret = config.encryption_key.clone();
        tokio::task::spawn_blocking(move || omni_crypto::field::derive_key(&secret))
    };
    let path = std::path::PathBuf::from(&config.database_path);
    let offset = config.day_offset_minutes;

    let (store, swept) = if config.cluster_mode {
        let url = config
            .database_url
            .as_deref()
            .ok_or("cluster primary URL missing")?;
        let pg = omni_store::pg::PgStore::open(omni_store::pg::PgConfig::new(url), offset)
            .await
            .map_err(|e| e.to_string())?;
        pg.heartbeat(&node_id, now)
            .await
            .map_err(|e| e.to_string())?;
        (Arc::new(omni_store::Store::Postgres(pg)), 0)
    } else {
        let path = path.clone();
        let node_id = node_id.clone();
        tokio::task::spawn_blocking(move || {
            let store = SqliteStore::open(&path, offset).map_err(|e| e.to_string())?;
            omni_store::maintenance::heartbeat(store.connection(), &node_id, now)
                .map_err(|e| e.to_string())?;
            let mut recovery = omni_store::open_connection(&path).map_err(|e| e.to_string())?;
            let swept = omni_store::writer::recover_pending(&mut recovery, &node_id, now, offset)
                .map_err(|e| e.to_string())?;
            let store = omni_store::Store::Sqlite {
                store: omni_store::lifecycle::shared(store),
                path,
                day_offset_minutes: offset,
            };
            Ok::<_, String>((Arc::new(store), swept))
        })
        .await
        .map_err(|e| e.to_string())??
    };
    let key = kdf.await.map_err(|e| e.to_string())?;
    #[allow(clippy::cast_precision_loss)]
    let holder = Arc::new(
        SnapshotHolder::build_from(store.clone(), key.clone(), now as f64)
            .await
            .map_err(|e| e.to_string())?,
    );
    let (redis, cluster_limiter) = if let omni_store::Store::Postgres(pg) = store.as_ref() {
        let url = config
            .redis_url
            .as_deref()
            .ok_or("cluster coordinator URL missing")?;
        let coord = Arc::new(
            omni_coord::redis::RedisCoord::connect(url, Default::default())
                .await
                .map_err(|e| e.to_string())?,
        );
        // Preseed below, before the listener, against the same pool the writer uses.
        let limiter = omni_cluster_limit::ClusterLimiter::new(
            coord.clone(),
            Arc::new(runtime::cluster::PgUsage::new(pg.clone())),
            Default::default(),
        );
        (Some(coord), Some(limiter))
    } else {
        (None, None)
    };
    let swept = if let (omni_store::Store::Postgres(pg), Some(cluster)) =
        (store.as_ref(), &cluster_limiter)
    {
        let snapshot = holder.load();
        let swept = omni_store::writer::recover_pending_postgres(pg, &node_id, now, |rows| {
            runtime::cluster::debit_recovered(cluster, &snapshot, &rows);
        })
        .await
        .map_err(|e| e.to_string())?;
        // Existing fleet pictures need the committed debit. Missing pictures
        // will read the same row from the primary when the seed starts below.
        cluster.flush_debits().await;
        swept
    } else {
        swept
    };

    let (miss, admin, control, refresh_store) =
        if let omni_store::Store::Postgres(pg) = store.as_ref() {
            let coord = redis.as_ref().ok_or("cluster coordinator missing")?;
            (
                MissResolver::from_backend(holder.clone(), store.clone(), MissConfig::default()),
                api::auth::AdminAuth::from_backend(
                    store.clone(),
                    Arc::new(api::auth::CoordKv::new(coord.clone())),
                    Arc::new(runtime::clock::now_ms),
                    api::auth::SESSION_TTL_MS,
                ),
                api::admin::ControlStore::from_postgres(pg.clone()),
                store.clone(),
            )
        } else {
            let now: api::auth::Clock = Arc::new(runtime::clock::now_ms);
            let miss = open_sqlite(&path, offset).await?;
            let admin = open_sqlite(&path, offset).await?;
            let control = open_sqlite(&path, offset).await?;
            let refresh = omni_store::Store::open(
                omni_store::StoreConfig::Sqlite { path: path.clone() },
                offset,
            )
            .await
            .map_err(|e| e.to_string())?;
            (
                MissResolver::new(
                    holder.clone(),
                    omni_store::lifecycle::shared(miss),
                    MissConfig::default(),
                ),
                api::auth::AdminAuth::new(
                    admin,
                    Arc::new(api::auth::MemoryKv::new(now.clone())),
                    now,
                    api::auth::SESSION_TTL_MS,
                ),
                api::admin::ControlStore::new(control),
                Arc::new(refresh),
            )
        };
    let quota_interval = store
        .get_settings()
        .await
        .map_err(|e| e.to_string())?
        .quota_poll_interval_ms;

    let (commit_tx, mut commit_rx) = tokio::sync::mpsc::channel(4096);
    let stream = redis.as_ref().map_or_else(
        || push::transport::Hub::single(&node_id),
        |coord| push::transport::Hub::with_console_fleet(coord.clone(), &node_id),
    );
    let writer = store
        .spawn_writer(WriterConfig {
            log_observer: Some(stream.clone()),
            node_id: node_id.clone(),
            day_offset_minutes: offset,
            commit_sink: Some(commit_tx),
            seed_delay: options.seed_delay,
            capacity: options
                .writer_capacity
                .unwrap_or(WriterConfig::default().capacity),
            ..WriterConfig::default()
        })
        .map_err(|e| e.to_string())?;
    let handle = writer.handle();
    if swept > 0 {
        tracing::info!(count = swept, "retired interrupted requests");
    }

    let limiter = cluster_limiter
        .as_ref()
        .map_or_else(RateLimiter::new, |cluster| {
            RateLimiter::with_cluster(cluster.clone())
        });
    // Before any listener/background consumer: serial ordered writer seeds,
    // receiving and installing each result rather than merely queueing work.
    // Per-key draining also keeps large boot snapshots within queue budgets.
    tokio::time::timeout(options.boot_seed_timeout, async {
        for key in holder.load().keys() {
            let Some(limits) = &key.limits else {
                continue;
            };
            #[allow(clippy::cast_precision_loss)]
            let at = runtime::clock::now_ms() as f64;
            if let Some(cluster) = &cluster_limiter {
                cluster.preseed_now(&key.id, limits, at).await;
                continue;
            }
            limiter.preseed(&key.id, limits, at);
            for job in limiter.take_seed_jobs() {
                let query = RateLimiter::seed_query(&job);
                if !handle.seed(query.clone()) {
                    return Err("boot seed writer queue unavailable".to_string());
                }
                loop {
                    let event = commit_rx.recv().await.ok_or("boot seed sink closed")?;
                    let installed = match &event {
                        omni_store::writer::Committed::Seed {
                            query: received,
                            result,
                        } => {
                            result
                                .as_ref()
                                .map_err(|e| format!("boot seed failed: {e}"))?;
                            received.subject == query.subject && received.tag == query.tag
                        }
                        omni_store::writer::Committed::Gap => {
                            return Err("boot completion delivery gap".into());
                        }
                        _ => false,
                    };
                    limiter.apply(event);
                    if installed {
                        break;
                    }
                }
            }
            if !limiter.is_preseeded(&key.id, limits) {
                return Err("boot seed capacity exceeded; not all windows installed".into());
            }
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|_| "boot seed installation timed out".to_string())??;

    // `OMNI_STATIC_DIR` is taken literally when set. Without it the binary
    // tries `public/` beside the executable, then the checkout's
    // `apps/dashboard/dist`.
    let static_dir = config.static_dir.clone().unwrap_or_else(default_static_dir);
    let static_root = http::static_files::resolve_root(&static_dir);
    if std::path::Path::new(&static_dir).exists() {
        tracing::info!(path = %static_dir, "dashboard directory resolved");
    } else {
        tracing::info!(path = %static_dir, "dashboard directory absent");
    }
    warn_plugins(options.root.as_deref(), &config.database_path);

    // All fallible startup work precedes task spawning. A failed bind drops
    // the owned writer (which signals stop), with no detached refresher tasks.
    let listener = TcpListener::bind((config.host.as_str(), config.port))
        .await
        .map_err(|e| format!("listen on {}:{} failed: {e}", config.host, config.port))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let (asker, applier) = limiter.spawn_consumer(handle.clone(), commit_rx);
    let refresher = holder
        .clone()
        .spawn_backend_refresher(store.clone(), Duration::from_millis(500));
    let preseeder = spawn_preseeder(holder.clone(), limiter.clone(), Duration::from_millis(500));
    let routing_bus = redis.as_ref().map(|coord| {
        runtime::routing::Routing::start(
            coord.clone(),
            node_id.clone(),
            store.clone(),
            holder.clone(),
        )
    });
    let routing = routing_bus.as_ref().map(|(tx, _, _)| tx.clone());

    let health = Arc::new(inference::dispatch::HealthOverlay::default());
    let shared_health = redis.as_ref().map(|_| {
        use omni_store::writer::{HealthCommitted, HealthWriter, HealthWriterConfig, Observed};
        let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
        let writer = HealthWriter::spawn(
            store.as_ref().clone(),
            HealthWriterConfig {
                commit_sink: Some(tx),
                ..HealthWriterConfig::default()
            },
        );
        let routing = routing.clone();
        let task = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                if let HealthCommitted::Written { row }
                | HealthCommitted::Uncertain {
                    observed: Observed::Row(row),
                    ..
                } = event
                    && let Some(routing) = &routing
                {
                    routing.committed(runtime::routing::RoutingChange::Health {
                        id: row.credential_id,
                        model: row.model,
                    });
                }
            }
        });
        (writer, task)
    });
    let overlay_sweeper = inference::dispatch::HealthOverlay::spawn_sweeper(
        health.clone(),
        inference::overlay::OVERLAY_TTL,
    );
    let telemetry = Arc::new(
        observability::telemetry::Telemetry::new(
            config.metrics_token.is_some(),
            config.metrics_max_series,
            &options.version,
        )
        .with_tracing(
            config.otlp_endpoint.as_deref(),
            config.otlp_headers.as_deref(),
            config.trace_sample,
            &options.version,
        ),
    );
    let http = {
        let t = telemetry.clone();
        let client = omni_providers::http::Client::new();
        if t.enabled() {
            client.with_on_response_head(Arc::new(move |provider, ms| t.http_head(provider, ms)))
        } else {
            client
        }
    };
    let http: Arc<dyn omni_providers::http::HttpClient> = Arc::new(http);
    let http: Arc<dyn omni_providers::http::HttpClient> = if let Some(traces) = &telemetry.tracing {
        Arc::new(observability::otlp::TraceHttp {
            inner: http,
            traces: traces.clone(),
            now: runtime::clock::now_ms,
        })
    } else {
        http
    };
    let mut oauth_refresher = oauth::refresh::Refresher::new(
        refresh_store,
        key.clone(),
        http.clone(),
        runtime::clock::now_ms,
    );
    if let Some(coord) = &redis {
        oauth_refresher.lock = Arc::new(oauth::refresh::CoordLock::new(coord.clone()));
    }
    oauth_refresher.routing = routing.clone();
    let oauth_refresher = Arc::new(oauth_refresher);
    let loop_lease = redis
        .as_ref()
        .map(|coord| (coord.clone() as Arc<dyn omni_coord::Coord>, node_id.clone()));
    let oauth_scheduler =
        oauth_refresher.start_scheduler(holder.clone(), stream.clone(), loop_lease.clone());
    let console_stream = observability::console::start(stream.clone(), &node_id);
    let mut maintenance = if let (Some(coord), Some(cluster), omni_store::Store::Postgres(pg)) =
        (&redis, &cluster_limiter, store.as_ref())
    {
        let cluster = cluster.clone();
        let holder = holder.clone();
        let hub = stream.clone();
        runtime::maintenance::start_postgres(
            pg.clone(),
            node_id.clone(),
            coord.clone(),
            move |rows| {
                let count = rows.len();
                runtime::cluster::debit_recovered(&cluster, &holder.load(), &rows);
                omni_store::writer::LogObserver::committed(hub.as_ref(), count, count);
            },
        )
    } else {
        runtime::maintenance::start(
            path.clone(),
            offset,
            node_id.clone(),
            handle.clone(),
            Arc::new(omni_coord::MemoryCoord::new(omni_coord::system_clock())),
        )
    };
    let quota_host = Arc::new(runtime::quota::GatewayHost {
        completed: Some({
            let hub = stream.clone();
            Arc::new(move || hub.invalidate("res:quota", None))
        }),
        holder: Some(holder.clone()),
        refresh: oauth_refresher.clone(),
        control: control.clone(),
    });
    let quota = match &redis {
        Some(coord) => omni_control::quota::runtime::Quota::coordinated(quota_host, coord.clone()),
        None => omni_control::quota::runtime::Quota::new(quota_host),
    };
    let quota_scheduler =
        runtime::quota::start(quota.clone(), stream.clone(), quota_interval, loop_lease);
    let (load, load_publisher) = redis.as_ref().map_or_else(
        || (inference::load::LoadRegistry::new(), None),
        |coord| {
            use omni_cluster_limit::load::{LoadOptions, LoadPublisher, LoadView};
            let view = LoadView::new();
            let publisher = LoadPublisher::spawn(
                coord.remote().clone(),
                view.clone(),
                omni_coord::system_clock(),
                LoadOptions {
                    replica: node_id.clone(),
                    ..LoadOptions::default()
                },
            );
            (inference::load::LoadRegistry::shared(view), Some(publisher))
        },
    );
    let deps = Arc::new(inference::dispatch::Deps {
        refresher: oauth_refresher,
        http,
        telemetry,
        writer: handle.clone(),
        holder,
        load,
        probes: redis
            .as_ref()
            .map_or_else(inference::load::Probes::new, |coord| {
                inference::load::Probes::shared(coord.remote().clone())
            }),
        providers: omni_router::Providers::builtin(),
        health: health.clone(),
        shared_health: shared_health.as_ref().map(|(writer, _)| writer.handle()),
        now: runtime::clock::now_ms,
        rand: runtime::clock::random,
    });
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    let app = Arc::new(http::server::App {
        quota,
        database_swap: tokio::sync::Mutex::new(()),
        quiesce: Arc::new(http::quiesce::Quiesce::default()),
        lifecycle: options.lifecycle,
        version: options.version.clone(),
        cluster: config.cluster_mode,
        redis: redis.clone(),
        stop: stop.clone(),
        deadline_workers: http::server::DeadlineWorkers::new(),
        deps,
        limiter,
        miss,
        node_id,
        keepalive: options.keepalive,
        idle_timeout: options.idle_timeout,
        bench_endpoints: options.bench_endpoints,
        bench_flush_timeout: options.bench_flush_timeout,
        metrics_token: config.metrics_token.clone(),
        static_root,
        admin,
        base_url_https: api::base_url_is_https(&config.base_url),
        control: control.with_base_url(&config.base_url),
        credential_key: key.clone(),
        connect: Arc::new(
            redis
                .as_ref()
                .map_or_else(oauth::connect::ConnectFlows::default, |coord| {
                    oauth::connect::ConnectFlows::new(coord.clone())
                }),
        ),
        body_logging_allowed: config.body_logging_allowed,
        day_offset_minutes: offset,
        reported_catalog_problems: std::sync::Mutex::default(),
        stream,
    });

    tracing::info!(host = %config.host, port = addr.port(), "omnigateway listening");

    let deadline = options.stop_deadline;
    let idle = options.idle_timeout;
    #[cfg(test)]
    let test_app = app.clone();
    #[cfg(test)]
    let snapshot_refresh = (
        refresher.abort_handle(),
        routing_bus.as_ref().map(|(_, _, task)| task.abort_handle()),
    );
    let task = tokio::spawn(async move {
        let (drain, _) = tokio::sync::watch::channel(false);
        let builder = http1_builder(idle);
        // Every connection task, so a drain that runs out of time can cancel
        // and join them (their finishers file 499s) before the writer closes.
        let mut conns = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = conns.join_next(), if !conns.is_empty() => {}
                accepted = listener.accept() => {
                    let Ok((sock, _)) = accepted else { continue };
                    if sock.set_nodelay(true).is_err() {
                        tracing::debug!("could not set TCP_NODELAY");
                    }
                    let app = app.clone();
                    let (sock, activity) = http::connection::IdleIo::new(sock, idle);
                    let requests = activity.clone();
                    let service = hyper::service::service_fn(move |req| {
                        requests.request(req.method() == hyper::Method::POST && matches!(http::server::route_path(req.uri().path()).as_ref(),
                            "/v1/messages" | "/v1/responses" | "/v1/chat/completions"));
                        let app = app.clone();
                        async move {
                            let response = http::server::handle(app, req).await?;
                            Ok::<_, std::convert::Infallible>(response)
                        }
                    });
                    let conn = builder.serve_connection(TokioIo::new(sock), service).with_upgrades();
                    let mut draining = drain.subscribe();
                    conns.spawn(async move {
                        tokio::pin!(conn);
                        tokio::select! {
                            result = &mut conn => if let Err(e) = result {
                                tracing::debug!(reason = %e, "connection ended with an error");
                            },
                            () = activity.expired() => {
                                // Dropping hyper drops the service/body as on a
                                // client disconnect: pumps, claims and finishers.
                                tracing::debug!("connection idle timeout");
                            }
                            _ = draining.changed() => {
                                conn.as_mut().graceful_shutdown();
                                drop(conn.await);
                            }
                        }
                    });
                }
                _ = stopped.changed() => break,
            }
        }
        drop(listener);
        app.stream.stop();
        console_stream.abort();
        drop(console_stream.await);
        if let Some(t) = &app.deps.telemetry.tracing {
            t.stop();
        }
        let shutdown_until = tokio::time::Instant::now() + deadline;
        if let Some(task) = quota_scheduler {
            task.abort();
            drop(task.await);
        }
        drop(tokio::time::timeout_at(shutdown_until, maintenance.stop()).await);
        drop(maintenance);
        oauth_scheduler.abort();
        drop(oauth_scheduler.await);
        tracing::info!(reason = "signal", "shutdown requested");
        drain.send_replace(true);
        if tokio::time::timeout_at(shutdown_until, async {
            while conns.join_next().await.is_some() {}
        })
        .await
        .is_err()
        {
            tracing::warn!(
                reason = "signal",
                "shutdown timed out waiting for connections to drain"
            );
        }
        // Connections still open past the deadline are cancelled here and
        // joined: dropping each one drops its response body, whose finisher
        // files the 499 row into the writer, which is closed only after.
        conns.abort_all();
        while conns.join_next().await.is_some() {}
        drop(tokio::time::timeout_at(shutdown_until, app.stream.drain_connections()).await);
        // Abort only requests cancellation. Join the body pumps as well so
        // their source/Finisher destructors finish before the writer closes.
        app.deadline_workers.shutdown().await;
        if let Some((health_writer, health_applier)) = shared_health {
            if let Err(e) = health_writer.close().await {
                tracing::warn!(reason = %e, "health writer close failed");
            }
            drop(health_applier.await);
        }
        #[cfg(test)]
        app.deadline_workers.before_writer_close();
        drop(tokio::time::timeout_at(shutdown_until, app.quota.drain()).await);
        drop(tokio::time::timeout_at(shutdown_until, app.deps.refresher.drain()).await);
        refresher.abort();
        drop(refresher.await);
        if let Some((tx, sub, task)) = routing_bus {
            drop((tx, sub));
            task.abort();
            drop(task.await);
        }
        drop(tokio::time::timeout_at(shutdown_until, app.deps.holder.drain_publications()).await);
        let bench_accounting = app.bench_endpoints && app.cluster;
        let writer_handle = writer.handle();
        drop(app);
        preseeder.abort();
        overlay_sweeper.abort();
        asker.abort();
        let stats = writer.close().await;
        drop(applier.await);
        if let Some(cluster) = cluster_limiter {
            cluster.shutdown().await;
            if bench_accounting {
                use std::sync::atomic::Ordering::Relaxed;
                let writer = writer_handle.stats();
                #[cfg(feature = "pg-queue-probe")]
                if let Some(s) = writer_handle.queue_probe_stats() {
                    tracing::warn!(
                        "benchmark PG queue overlap after drain finishes={} finishesWithQueuedOptional={} queuedOptional={} sameEpochQueuedOptional={} shedOptionalWithFinish={} shedOptionalUnmatched={} shedTrackingOverflow={} acceptedOptional={}",
                        s.finishes,
                        s.finishes_with_queued_optional,
                        s.queued_optional,
                        s.same_epoch_queued_optional,
                        s.shed_optional_with_finish,
                        s.shed_optional_unmatched,
                        s.shed_tracking_overflow,
                        s.accepted_optional,
                    );
                }
                let m = cluster.metrics();
                // The harness captures warn and above. The formatter drops
                // nonstandard fields, so put these fixed counters in the
                // bench-only message; none can contain external data.
                tracing::warn!(
                    "benchmark completion accounting after drain \
                     terminalDropped={} optionalDropped={} failedEvents={} sinkDropped={} \
                     debitsQueued={} debitRowsApplied={} debitRowsCovered={} \
                     debitRowsUnseeded={} debitBucketsLost={} pendingDebitEntries={}",
                    writer.terminal_dropped,
                    writer.optional_dropped,
                    writer.failed,
                    writer.sink_dropped,
                    m.debits_queued.load(Relaxed),
                    m.debit_rows_applied.load(Relaxed),
                    m.debit_rows_covered.load(Relaxed),
                    m.debit_rows_unseeded.load(Relaxed),
                    m.debit_buckets_lost.load(Relaxed),
                    cluster.debits_pending().0,
                );
            }
        }
        drop(load_publisher);
        if let Some(redis) = redis {
            redis.shutdown().await;
        }
        match stats {
            Ok(s) => {
                if s.dropped > 0 || s.failed > 0 {
                    tracing::warn!(
                        count = s.dropped,
                        rawCount = s.failed,
                        "request log writer lost events (count=dropped, rawCount=failed)"
                    );
                }
                Ok(())
            }
            Err(e) => {
                tracing::error!(reason = %e, "request log writer failed to flush");
                Err(e.to_string())
            }
        }
    });
    Ok(Running {
        addr,
        stop,
        task,
        #[cfg(test)]
        app: test_app,
        #[cfg(test)]
        snapshot_refresh,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::AsyncWriteExt as _;

    /// npm links `<prefix>/bin/omnigateway` to the platform package's binary,
    /// and macOS reports the invoked (symlink) path as the executable.
    #[cfg(unix)]
    #[test]
    fn static_dir_follows_symlinked_executable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pkg = dir.path().join("pkg");
        std::fs::create_dir_all(pkg.join("public")).expect("public");
        std::fs::write(pkg.join("omnigateway"), b"").expect("binary");
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).expect("bin");
        std::os::unix::fs::symlink(pkg.join("omnigateway"), bin.join("omnigateway")).expect("link");
        let found = super::static_dir_for(Some(bin.join("omnigateway")));
        assert_eq!(
            std::fs::canonicalize(found).expect("found"),
            std::fs::canonicalize(pkg.join("public")).expect("public")
        );
    }

    #[test]
    fn auth_refusal_id_is_no_later_than_logged_start() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .expect("runtime")
            .block_on(async {
                use tokio::io::AsyncReadExt as _;

                let dir = tempfile::tempdir().expect("tempdir");
                let path = dir.path().join("gateway.db");
                let env = std::collections::HashMap::from([
                    (
                        "OMNI_ENCRYPTION_KEY".into(),
                        "test-encryption-key-0123456789".into(),
                    ),
                    ("OMNI_DB_PATH".into(), path.to_str().expect("path").into()),
                ]);
                let mut config = omni_gateway_core::config::load_config(&env, || 0).expect("config");
                config.port = 0;
                let running = crate::start(config, crate::Options::default())
                    .await
                    .expect("start");

                // Hold the only blocking worker so the auth miss cannot finish
                // in the same millisecond that the proxy records its start.
                let (release, gate) = tokio::sync::oneshot::channel::<()>();
                let held = tokio::task::spawn_blocking(move || drop(gate.blocking_recv()));
                let mut socket = tokio::net::TcpStream::connect(running.addr)
                    .await
                    .expect("connect");
                socket
                    .write_all(b"POST /v1/messages HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer sk-omni-unknown\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}")
                    .await
                    .expect("write");
                tokio::time::timeout(Duration::from_secs(5), async {
                    while running.app.miss.in_flight() == 0 {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    let observed_at = crate::runtime::clock::now_ms();
                    while crate::runtime::clock::now_ms() <= observed_at {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                })
                .await
                .expect("auth miss crossed a wall-clock millisecond");
                release.send(()).expect("release auth lookup");
                held.await.expect("blocking worker");

                let mut response = Vec::new();
                tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut response))
                    .await
                    .expect("response deadline")
                    .expect("read response");
                assert!(response.starts_with(b"HTTP/1.1 401"));
                running.shutdown();
                running.wait().await.expect("stop");

                let db = rusqlite::Connection::open(path).expect("open logs");
                let (id, at): (String, i64) = db
                    .query_row(
                        "SELECT id, at FROM request_logs WHERE status = 401 AND error_code = 'AUTH'",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .expect("auth refusal row");
                let uuid = id.strip_prefix("req_").expect("request ID prefix");
                assert_eq!(uuid.as_bytes()[14], b'7');
                let id_ms = i64::from_str_radix(&uuid[..13].replace('-', ""), 16)
                    .expect("UUIDv7 timestamp");
                assert!(id_ms <= at, "UUIDv7 time {id_ms} is after log start {at}");
            });
    }

    /// Review A4-I1 over HTTP: a client that hangs up while its login's
    /// Argon2 verification runs does not free that verification's slot. The
    /// stored hash uses t=40 (19 MiB, a few seconds), so the job outlives
    /// the connection by a wide margin.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hung_up_login_keeps_its_hashing_slot_until_argon2_finishes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("gateway.db");
        {
            let store = omni_store::SqliteStore::open(&path, 0).expect("open");
            // An argon2id hash of "correct-horse-battery", m=19456, t=40
            // (t deliberately raised): verification honours the stored parameters.
            store
                .connection()
                .execute(
                    "INSERT INTO settings (key, value) VALUES ('adminPasswordHash', ?)",
                    ["$argon2id$v=19$m=19456,t=40,p=1$t+bb0UkoQ0wovwgdTOvnEc7mm1XTbABXL7r8RMlrGCc$KvvTq59OWsxxKPGifAvoPd2OVA5js6CNGZoVpFGKQ1Y"],
                )
                .expect("hash");
        }
        let env = std::collections::HashMap::from([
            (
                "OMNI_ENCRYPTION_KEY".into(),
                "test-encryption-key-0123456789".into(),
            ),
            ("OMNI_DB_PATH".into(), path.to_str().expect("path").into()),
        ]);
        let mut config = omni_gateway_core::config::load_config(&env, || 0).expect("config");
        config.port = 0;
        let running = crate::start(config, crate::Options::default())
            .await
            .expect("start");
        let permits = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        assert_eq!(running.app.admin.idle_hashing_permits(), permits);

        let mut s = tokio::net::TcpStream::connect(running.addr)
            .await
            .expect("connect");
        let body = r#"{"password":"anything-at-all"}"#;
        s.write_all(
            format!(
                "POST /api/login HTTP/1.1\r\nhost: x\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .expect("write");
        // Wait for verification to take its slot, then hang up.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while running.app.admin.idle_hashing_permits() == permits {
            assert!(
                tokio::time::Instant::now() < deadline,
                "verify never started"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        drop(s);
        // Long enough for hyper to drop the cancelled request future.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            running.app.admin.idle_hashing_permits(),
            permits - 1,
            "the hung-up login's slot was freed while Argon2 still ran"
        );
        // The slot comes back once the job itself ends.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        while running.app.admin.idle_hashing_permits() < permits {
            assert!(
                tokio::time::Instant::now() < deadline,
                "slot never returned"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        running.shutdown();
        running.wait().await.expect("stop");
    }

    /// b1-refresh-r2, lifecycle: a credential publication whose request was
    /// cancelled is still running on the blocking pool. Shutdown waits for it
    /// (within the grace period) instead of closing underneath it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[allow(clippy::await_holding_lock)] // The held lock is what keeps the job in flight.
    async fn shutdown_waits_for_a_cancelled_requests_snapshot_publication() {
        use std::future::Future as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("gateway.db");
        let env = std::collections::HashMap::from([
            (
                "OMNI_ENCRYPTION_KEY".into(),
                "test-encryption-key-0123456789".into(),
            ),
            ("OMNI_DB_PATH".into(), path.to_str().expect("path").into()),
        ]);
        let mut config = omni_gateway_core::config::load_config(&env, || 0).expect("config");
        config.port = 0;
        let running = crate::start(
            config,
            crate::Options {
                stop_deadline: Duration::from_secs(60),
                ..crate::Options::default()
            },
        )
        .await
        .expect("start");
        let holder = running.app.deps.holder.clone();
        let backend = running.app.deps.refresher.store.clone();
        let omni_store::Store::Sqlite { store, .. } = backend.as_ref() else {
            panic!("the gateway boots on SQLite");
        };
        let held = store.lock().expect("refresh store");
        let mut publication = Box::pin(holder.refresh_credential(backend.clone(), "c".into()));
        std::future::poll_fn(|cx| {
            assert!(publication.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(publication); // The request was cancelled; its job was not.
        running.shutdown();
        let started = tokio::time::Instant::now();
        let stopped = tokio::spawn(running.wait());
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(
            !stopped.is_finished(),
            "shutdown finished while a snapshot publication was still running"
        );
        drop(held);
        stopped.await.expect("join").expect("stop");
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "shutdown ran out its grace period instead of seeing the job end"
        );
    }
}
