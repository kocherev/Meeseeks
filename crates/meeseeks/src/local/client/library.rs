//! Local owner controls. New packages are admitted only through the Core socket.
use super::exchange;
use anyhow::{Result, anyhow, bail, ensure};
use meeseeks::skills::{Package, Receipt};
use meeseeks_device::{
    REQUEST_LIMIT, Request,
    library::{Confirmation, Operation, Query, Response, validate_change},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Read},
    path::Path,
};
use uuid::Uuid;

fn input<T: DeserializeOwned>() -> Result<T> {
    ensure!(
        !io::stdin().is_terminal(),
        "Pipe one JSON object into this command."
    );
    let mut bytes = Vec::new();
    io::stdin()
        .take(REQUEST_LIMIT as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() < REQUEST_LIMIT, "Library input too large.");
    // Serde errors can contain private field names or parts of the instructions.
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("Check the library JSON fields and types."))
}

pub(super) async fn run(home: &Path, args: &[&str]) -> Result<Value> {
    let fresh = || Uuid::new_v4().to_string();
    let (request, operation) = match args {
        ["skills", "list"] => (fresh(), Operation::Skills),
        ["connections", "list"] => (fresh(), Operation::Connections),
        [area, "audit", rest @ ..] if rest.len() <= 1 => {
            let limit = rest.first().map(|n| n.parse()).transpose()?.unwrap_or(20);
            let audit = if *area == "skills" {
                Operation::SkillAudit { limit }
            } else {
                Operation::ConnectionAudit { limit }
            };
            (fresh(), audit)
        }
        ["skills", "apply", key, revision] => (
            key.to_string(),
            Operation::Skill {
                expected_revision: revision.parse()?,
                change: input()?,
            },
        ),
        ["connections", "apply", key, revision] => (
            key.to_string(),
            Operation::Connection {
                expected_revision: revision.parse()?,
                change: input()?,
            },
        ),
        ["skills", "import", key, revision] => return import(home, key, revision.parse()?).await,
        _ => bail!("Check the library command and arguments with meeseeks help."),
    };
    let query = Query { request, operation };
    let value = exchange(home, query.to_request()?).await?;
    let reply: Confirmation =
        serde_json::from_value(value).map_err(|_| anyhow!("Invalid library reply."))?;
    Ok(match reply.verify(&query)? {
        Response::Skills { catalog, snapshot } => json!({"catalog":catalog,"snapshot":snapshot}),
        Response::SkillAudit(rows) => serde_json::to_value(rows)?,
        Response::Skill(receipt) => serde_json::to_value(receipt)?,
        Response::Connections(snapshot) => serde_json::to_value(snapshot)?,
        Response::ConnectionAudit(rows) => serde_json::to_value(rows)?,
        Response::Connection(receipt) => serde_json::to_value(receipt)?,
    })
}

async fn import(home: &Path, request: &str, expected_revision: i64) -> Result<Value> {
    validate_change(request, expected_revision)?;
    let package: Package = input()?;
    let reviewed = package.reviewed()?;
    let command = Request::ImportSkill {
        request: request.to_string(),
        expected_revision,
        package: serde_json::to_value(package)?,
    };
    let value = exchange(home, command).await.map_err(|_| {
        anyhow!(
            "Skill import unconfirmed. Check the audit or retry the same input, ID and revision."
        )
    })?;
    let receipt: Receipt =
        serde_json::from_value(value).map_err(|_| anyhow!("Invalid skill import receipt."))?;
    ensure!(
        receipt.action == "import"
            && receipt.actor.is_none()
            && receipt.agent.is_none()
            && receipt.group.is_none()
            && receipt.enabled.is_none()
            && receipt.revision == expected_revision + 1
            && receipt.id == reviewed.id
            && receipt.version == reviewed.version
            && receipt.digest == reviewed.digest,
        "Unexpected skill import receipt."
    );
    Ok(serde_json::to_value(receipt)?)
}
