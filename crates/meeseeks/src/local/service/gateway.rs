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

#[derive(Debug)]
pub(super) enum ClientError {
    Upgrade,
    Changed,
}
impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Upgrade => "Update this client to use the current agents.",
            Self::Changed => "The agent or roster changed. Refresh and try again.",
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct DeviceCall<'a> {
    pub id: &'a str,
    pub roster: bool,
    pub context: bool,
}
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

pub(super) async fn serve(
    listener: UnixListener,
    https: Option<tls::Listener>,
    service: Arc<Service>,
) -> Result<()> {
    let app = Router::new()
        .route("/v1/request", post(handle))
        .layer(DefaultBodyLimit::max(
            REQUEST_LIMIT + meeseeks_device::image::MAX_ENCODED,
        ));
    let local = axum::serve(listener, app.clone().with_state(service.clone()));
    if let Some(https) = https {
        let network = app
            .route(
                "/v1/redeem",
                post(redeem).layer(DefaultBodyLimit::max(1024)),
            )
            .with_state(service);
        tokio::select! {
            result=local => result?,
            result=https.serve(network) => result?,
        }
    } else {
        local.await?;
    }
    Ok(())
}

async fn redeem(
    Shared(service): Shared<Arc<Service>>,
    Json(payload): Json<Redemption>,
) -> Result<StatusCode, StatusCode> {
    if ![&payload.invitation, &payload.device_id]
        .iter()
        .all(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let store = service.store.lock().await;
    if store.stopping.is_some() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let valid = store
        .invitations
        .redeem(
            &fingerprint(&payload.invitation),
            &payload.device_id,
            now().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if valid {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}

async fn handle(
    Shared(service): Shared<Arc<Service>>,
    headers: HeaderMap,
    request: axum::extract::Request,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| t.len() == 64)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let id = fingerprint(token);
    let multi_agent = headers.get("x-meeseeks-agents").is_some_and(|v| v == "1");
    // Check access before buffering an attachment. Recheck under the store lock before dispatch.
    if !service
        .store
        .lock()
        .await
        .devices
        .active(&id)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    use axum::extract::FromRequest;
    let Json(request) = Json::<Request>::from_request(request, &())
        .await
        .map_err(|rejection| rejection.status())?;
    let call = DeviceCall {
        id: &id,
        roster: multi_agent && headers.get("x-meeseeks-roster").is_some_and(|v| v == "1"),
        context: headers.get("x-meeseeks-context").is_some_and(|v| v == "1"),
    };
    let result = service.handle(request, Some(call)).await.map_err(|err| {
        if err.is::<Denied>() {
            StatusCode::UNAUTHORIZED
        } else if let Some(kind) = err.downcast_ref::<ClientError>() {
            match kind {
                ClientError::Changed => StatusCode::CONFLICT,
                ClientError::Upgrade => StatusCode::UPGRADE_REQUIRED,
            }
        } else if err.is::<tokio::sync::TryAcquireError>() {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::BAD_REQUEST
        }
    })?;
    // Older clients label every job as Chad's. Never skip an event or revoke their pairing.
    if !multi_agent
        && result["changes"].as_array().is_some_and(|changes| {
            changes
                .iter()
                .any(|c| c["job"]["agent"] != Agent::Chad.id())
        })
    {
        return Err(StatusCode::UPGRADE_REQUIRED);
    }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}
