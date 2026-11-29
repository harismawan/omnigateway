//! The key holder's HTTP surface.

use hyper::body::Incoming;
use hyper::{Request, Response};
use omni_ir::error::ErrorCode;

use crate::api::{self, ApiError};
use crate::http::server::{App, Body};

pub async fn history(app: &App, req: Request<Incoming>) -> Result<Response<Body>, ApiError> {
    api::require_client(req.headers(), &app.admin).await?;
    let raw = req.uri().query().unwrap_or_default().to_owned();
    let reader = app.control.reader().await?;
    let now = crate::runtime::clock::now_ms() as f64;
    if let Some(pg) = reader.postgres() {
        return Ok(api::json_ok(
            omni_control::quota::client::history_postgres(pg, &raw, now)
                .await
                .map_err(crate::api::admin::failure)?,
        ));
    }
    Ok(api::json_ok(
        reader
            .run(move |s| omni_control::quota::client::history(s, &raw, now))
            .await?,
    ))
}

pub async fn quota(app: &App, req: Request<Incoming>) -> Result<Response<Body>, ApiError> {
    api::require_client(req.headers(), &app.admin).await?;
    let reader = app.control.reader().await?;
    let now = crate::runtime::clock::now_ms() as f64;
    if let Some(pg) = reader.postgres() {
        return Ok(api::json_ok(
            omni_control::quota::client::accounts_postgres(pg, now)
                .await
                .map_err(crate::api::admin::failure)?,
        ));
    }
    Ok(api::json_ok(
        reader
            .run(move |s| omni_control::quota::client::accounts(s, now))
            .await?,
    ))
}

pub async fn usage(app: &App, req: Request<Incoming>) -> Result<Response<Body>, ApiError> {
    let id = api::require_client(req.headers(), &app.admin).await?;
    let raw = req.uri().query().unwrap_or_default().to_owned();
    let reader = app.control.reader().await?;
    let now = crate::runtime::clock::now_ms() as f64;
    if let Some(pg) = reader.postgres() {
        return Ok(api::json_ok(
            omni_control::logs::reports::usage_postgres(pg, &raw, now, Some(&id))
                .await
                .map_err(crate::api::admin::failure)?,
        ));
    }
    Ok(api::json_ok(
        reader
            .run(move |s| omni_control::logs::reports::client_usage(s, &raw, now, &id))
            .await?,
    ))
}

pub async fn logs(app: &App, req: Request<Incoming>) -> Result<Response<Body>, ApiError> {
    let id = api::require_client(req.headers(), &app.admin).await?;
    let raw = req.uri().query().unwrap_or_default().to_owned();
    let reader = app.control.reader().await?;
    if let Some(pg) = reader.postgres() {
        return Ok(api::json_ok(
            omni_control::logs::client_page_postgres(pg, &raw, &id)
                .await
                .map_err(crate::api::admin::failure)?,
        ));
    }
    Ok(api::json_ok(
        reader
            .run(move |s| omni_control::logs::client_page(s, &raw, &id))
            .await?,
    ))
}

pub async fn summary(app: &App, req: Request<Incoming>) -> Result<Response<Body>, ApiError> {
    let id = api::require_client(req.headers(), &app.admin).await?;
    let reader = app.control.reader().await?;
    let offset = app.day_offset_minutes;
    let now = crate::runtime::clock::now_ms();
    if let Some(pg) = reader.postgres() {
        return Ok(api::json_ok(
            omni_control::api::client_summary_postgres(pg, &id, now, offset)
                .await
                .map_err(crate::api::admin::failure)?,
        ));
    }
    Ok(api::json_ok(
        reader
            .run(move |s| omni_control::api::client_summary(s, &id, now, offset))
            .await?,
    ))
}

pub async fn login(app: &App, req: Request<Incoming>) -> Result<Response<Body>, ApiError> {
    let headers = req.headers().clone();
    let fields = api::read_json_fields(req, app.idle_timeout, &["key"]).await?;
    let token = match fields.string("key") {
        Some(key) => app.admin.login_client(key).await?,
        None => None,
    };
    let Some(token) = token else {
        tracing::info!(reason = "invalid credentials", "client login failed");
        return Err(ApiError::new(ErrorCode::Auth, "invalid api key"));
    };
    tracing::info!("client login succeeded");
    let cookie = api::session_cookie(
        &headers,
        app.base_url_https,
        &token,
        app.admin.max_age_secs(),
    );
    Ok(api::json(200, "{\"ok\":true}".to_owned(), Some(cookie)))
}
