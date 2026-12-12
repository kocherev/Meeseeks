use super::*;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State as Shared},
    http::{HeaderMap, StatusCode, header},
    routing::post,
};
use turso::Connection;

pub(super) const MAX_WAITERS: usize = 64;

#[derive(Debug)]
pub(super) struct Denied;
impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Device not authorized.")
    }
}

pub(super) struct Devices(Connection);

impl Devices {
    pub async fn open(db: Connection) -> Result<Self> {
        db.execute(
            "CREATE TABLE IF NOT EXISTS devices (
            id TEXT PRIMARY KEY NOT NULL, revoked INTEGER NOT NULL DEFAULT 0
        )",
            (),
        )
        .await?;
        Ok(Self(db))
    }

    pub async fn pair(&self, id: &str) -> Result<Value> {
        ensure!(
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid device ID."
        );
        self.0
            .execute("INSERT INTO devices(id) VALUES (?1)", [id])
            .await?;
        Ok(json!({"id":id}))
    }

    pub async fn active(&self, id: &str) -> Result<bool> {
        let mut rows = self
            .0
            .query("SELECT 1 FROM devices WHERE id=?1 AND revoked=0", [id])
            .await?;
        Ok(rows.next().await?.is_some())
    }

    pub async fn revoke(&self, id: &str) -> Result<Value> {
        ensure!(
            self.0
                .execute("UPDATE devices SET revoked=1 WHERE id=?1", [id])
                .await?
                == 1,
            "Unknown device."
        );
        Ok(json!({"id":id,"revoked":true}))
    }

    pub async fn list(&self) -> Result<Value> {
        let mut rows = self
            .0
            .query("SELECT id,revoked FROM devices ORDER BY rowid", ())
            .await?;
        let mut result = Vec::new();
        while let Some(row) = rows.next().await? {
            result.push(json!({"id":row.get::<String>(0)?,"revoked":row.get::<i64>(1)?!=0}));
        }
        Ok(Value::Array(result))
    }
}

pub(super) async fn serve(listener: UnixListener, service: Arc<Service>) -> Result<()> {
    let app = Router::new()
        .route("/v1/request", post(handle))
        .layer(DefaultBodyLimit::max(REQUEST_LIMIT - 1))
        .with_state(service);
    axum::serve(listener, app).await?;
    Ok(())
}

async fn handle(
    Shared(service): Shared<Arc<Service>>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| t.len() == 64)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let result = service
        .handle(request, Some(&fingerprint(token)))
        .await
        .map_err(|err| {
            if err.is::<Denied>() {
                StatusCode::UNAUTHORIZED
            } else if err.is::<tokio::sync::TryAcquireError>() {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::BAD_REQUEST
            }
        })?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}
