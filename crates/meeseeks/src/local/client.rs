mod library;

use super::*;
use crate::state::Profile;
use anyhow::bail;
use meeseeks::ledger::{Event, Job};
use meeseeks_device::{Agent, roster::Roster};
use serde_json::json;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::process::Stdio;
use tokio::process::Command;
use tokio::time::{sleep, timeout};
use uuid::Uuid;
async fn device(dir: &Path, args: &[&str]) -> Result<()> {
    let device = Device::open(dir).await?;
    let result = match args {
        ["queue", message] => device.queue(message).await?,
        ["queue", "--agent", id, message] => device.enqueue_for(id.parse()?, message, None).await?,
        ["sync"] => device.sync(false).await?,
        ["history"] => device.history().await?,
        ["history", "--agent", id] => device.history_for(id.parse()?).await?,
        ["follow"] => return device.follow().await,
        ["logout"] => {
            device.logout().await?;
            json!({"signed_out":true})
        }
        _ => bail!("Use queue MESSAGE, sync, follow, history or logout."),
    };
    println!("{result}");
    Ok(())
}

const HELP: &str = "Meeseeks Core
  meeseeks                       Chat locally, attaching if the service is running
  meeseeks login                 Sign in to this profile with ChatGPT
  meeseeks pair DIR              Create a private local test device
  meeseeks invite FILE.meeseeks  Save a single-use invitation for five minutes
  meeseeks join FILE.meeseeks DIR   Pair a new HTTPS client
  meeseeks devices | revoke ID   List or revoke paired devices
  meeseeks device DIR queue [--agent ID] MSG  Save a message offline
  meeseeks device DIR sync | follow | history [--agent ID]
  meeseeks device DIR logout     Revoke this device and clear its cache
  meeseeks start | serve [--https PORT]  Enable HTTPS only on 127.0.0.1
  meeseeks serve --listen IP:PORT --host HOST   Serve paired devices at an explicit address
  meeseeks reset-devices         Revoke devices and hold unfinished jobs after an offline restore
  meeseeks status | stop         Inspect the service or stop it while idle
  meeseeks agents                 Show agent IDs, roles and the main agent
  meeseeks agents apply REQUEST REVISION   Read one roster change as JSON from stdin
  meeseeks agents soul ID [REVISION]       Read a versioned Soul record
  meeseeks soul ID [REVISION]              Export the Markdown text to stdout
  meeseeks skills list                     Show the catalog and snapshot.revision
  meeseeks skills audit [N]                Show the latest 1–100 changes (default 20)
  meeseeks skills apply REQUEST REVISION   Read one skill action as JSON from stdin
  meeseeks skills import REQUEST REVISION  Read a reviewed package as JSON from stdin
  meeseeks connections list                Show approved feeds and the current revision
  meeseeks connections audit [N]           Show the latest 1–100 changes (default 20)
  meeseeks connections apply REQUEST REVISION   Read one feed switch as JSON from stdin
  meeseeks chat --agent ID        Open a specific agent on the running service
  meeseeks submit [--agent ID] [--id ID] [MESSAGE]   Queue one message (or read stdin)
  meeseeks submit '/remind in 10m Check notes'   Set a reminder or use /remind list
  meeseeks report N              Read an archived pilot report as JSON
  meeseeks memory set SCOPE TOPIC [VERSION]     Save an approved note from stdin
  meeseeks memory retire SCOPE TOPIC VERSION    Stop using a note
  meeseeks memory settings ID                  Check automatic memory for this agent
  meeseeks memory capture ID REVISION on|off   Set automatic memory
  meeseeks memory visible ID [TOPIC]           List effective private and shared notes
  meeseeks memory history ID TOPIC             Check source, audience and revision history
  meeseeks memory apply ID REQUEST             Read a memory action as JSON from stdin
  meeseeks memory list SCOPE                   Show current notes and versions
  meeseeks memory recall AGENT QUESTION        Preview relevant notes
  meeseeks memory index SCOPE TOPIC VERSION    Index one revision in Hindsight
  meeseeks memory search AGENT QUESTION        Search with Hindsight and local notes
  meeseeks memory banks                       Reserve bank IDs with the service stopped
  meeseeks computer status AGENT               Show saved files and worker installation status
  meeseeks computer read AGENT NAME            Read a saved file as JSON
  meeseeks computer audit AGENT [N]            Show the latest 1–100 runs (default 20)
  meeseeks jobs                  List the latest 20 receipts
  meeseeks job N | wait N        Read job details or wait for the answer
  meeseeks cancel N              Stop a job or an active handoff linked to it
  meeseeks events [AFTER] [--follow]    Replay status changes from a cursor";

pub async fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if matches!(&args[..], ["profile-format"]) {
        println!("{PROFILE_FORMAT}");
        return Ok(());
    }
    if matches!(&args[..], ["help" | "--help" | "-h"]) {
        println!("{HELP}");
        return Ok(());
    }
    if let ["device", dir, rest @ ..] = &args[..] {
        return device(Path::new(dir), rest).await;
    }
    if let ["join", file, dir] = &args[..] {
        let id = pairing::join(Path::new(file), Path::new(dir)).await?;
        println!("{}", serde_json::json!({"id":id}));
        return Ok(());
    }
    if let ["memory", "gate", file] = &args[..] {
        hindsight::gate::run(Path::new(file)).await;
    }
    let home = Profile::home()?;
    private_home(&home)?;
    let home = home.as_path();
    let response = match &args[..] {
        ["reminder-mcp"] => return super::tools::serve(home.into(), false).await,
        ["owner-mcp"] => return super::tools::serve(home.into(), true).await,
        ["chat", "--agent", id] => return chat(home, Some(id.parse()?)).await,
        ["agents"] => exchange(home, Request::Roster).await?,
        ["skills" | "connections", ..] => library::run(home, &args).await?,
        ["agents", "soul", id, rest @ ..] | ["soul", id, rest @ ..] if rest.len() <= 1 => {
            let value = exchange(
                home,
                Request::AgentSoul {
                    agent: id.parse()?,
                    revision: rest.first().map(|r| r.parse()).transpose()?,
                },
            )
            .await?;
            if args[0] == "soul" {
                let soul: meeseeks_device::roster::Soul = serde_json::from_value(value)?;
                io::stdout().write_all(soul.text.as_bytes())?;
                return Ok(());
            }
            value
        }
        ["agents", "apply", key, revision] => {
            let mut text = String::new();
            io::stdin()
                .take(REQUEST_LIMIT as u64)
                .read_to_string(&mut text)?;
            ensure!(text.len() < REQUEST_LIMIT, "Change too large.");
            exchange(
                home,
                Request::RosterEdit {
                    request: key.to_string(),
                    expected_revision: revision.parse()?,
                    action: serde_json::from_str(&text)?,
                },
            )
            .await?
        }
        ["invite", file] => {
            let key = pairing::secret();
            let endpoint = serde_json::from_value(
                exchange(
                    home,
                    Request::Invite {
                        digest: fingerprint(&key),
                    },
                )
                .await?,
            )?;
            pairing::invite(Path::new(file), endpoint, key)?;
            serde_json::json!({"expires_in_seconds":300})
        }
        ["pair", dir] => {
            let id = pairing::local(Path::new(dir), home)?;
            exchange(home, Request::Pair { id }).await?
        }
        ["devices"] => exchange(home, Request::Devices).await?,
        ["revoke", id] => exchange(home, Request::Revoke { id: id.to_string() }).await?,
        ["reset-devices"] => service::reset_devices(home).await?,
        ["serve", "--listen", address, "--host", host] => {
            return service::serve(home, Some((address.parse()?, host.to_string()))).await;
        }
        ["login"] => {
            let profile = Profile::open(home).await?;
            let state = profile.main().await?;
            ensure!(
                state.runtime_home.is_some(),
                "This profile uses its original Codex home. Use codex login."
            );
            let status = crate::codex::Codex::command(&state)
                .arg("login")
                .status()
                .await?;
            ensure!(status.success(), "Codex sign-in failed.");
            return Ok(());
        }
        [mode @ ("start" | "serve"), options @ ..] => {
            let (detached, options) = match options {
                ["--detached", rest @ ..] if *mode == "serve" => (true, rest),
                _ => (false, options),
            };
            let port = match options {
                [] => None,
                ["--https", port] => Some(port.parse::<u16>()?),
                _ => bail!("{HELP}"),
            };
            if *mode == "serve" {
                if detached {
                    rustix::process::setsid()?;
                }
                return service::serve(
                    home,
                    port.map(|port| {
                        (
                            (std::net::Ipv4Addr::LOCALHOST, port).into(),
                            "127.0.0.1".to_owned(),
                        )
                    }),
                )
                .await;
            }
            start(home, port).await?
        }
        ["status"] => exchange(home, Request::Status).await?,
        ["stop"] => exchange(home, Request::Stop).await?,
        ["jobs"] => exchange(home, Request::Jobs { agent: None }).await?,
        ["cancel", id] => exchange(home, Request::Cancel { id: id.parse()? }).await?,
        ["report", id] => exchange(home, Request::Report { id: id.parse()? }).await?,
        ["memory", "banks"] => {
            let path = std::env::var_os("MEESEEKS_HINDSIGHT_CONFIG")
                .context("Configure Hindsight before reserving banks.")?;
            let client = hindsight::Client::open(Path::new(&path), home)?;
            let state = Profile::open(home).await?;
            let mut notes = meeseeks::memory::Notebook::open(state.db.clone()).await?;
            let agents = state
                .registry
                .snapshot()
                .await?
                .active()
                .collect::<Vec<_>>();
            json!(
                notes
                    .reserve_agent_banks(&client.destination, &agents)
                    .await?
            )
        }
        ["memory", rest @ ..] => exchange(home, memory_request(rest)?).await?,
        ["computer", rest @ ..] => inspect_computer(home, rest).await?,
        ["job", id] => {
            exchange(
                home,
                Request::Job {
                    agent: None,
                    id: id.parse()?,
                    wait: false,
                },
            )
            .await?
        }
        ["wait", id] => return wait(home, id.parse()?, None).await,
        ["events"] => return events(home, 0, false).await,
        ["events", "--follow"] => return events(home, 0, true).await,
        ["events", after] => return events(home, after.parse()?, false).await,
        ["events", after, "--follow"] => return events(home, after.parse()?, true).await,
        ["submit", rest @ ..] => {
            let (agent, rest) = match rest {
                ["--agent", id, rest @ ..] => (Some(id.parse()?), rest),
                ["--agent"] => bail!("Missing agent ID."),
                _ => (None, rest),
            };
            let (id, input) = match rest {
                ["--id", key, input @ ..] => (Some(*key), input),
                ["--id"] => bail!("Missing request ID."),
                _ => (None, rest),
            };
            let prompt = match input {
                [text] => text.to_string(),
                [] if !io::stdin().is_terminal() => {
                    let mut buf = String::new();
                    io::stdin()
                        .take(REQUEST_LIMIT as u64)
                        .read_to_string(&mut buf)?;
                    ensure!(buf.len() < REQUEST_LIMIT, "Message too large.");
                    buf
                }
                _ => bail!("Provide one quoted message or pipe it to submit."),
            };
            submit(home, agent, id, prompt).await?
        }
        _ => bail!("{HELP}"),
    };
    println!("{response}");
    Ok(())
}

async fn inspect_computer(home: &Path, args: &[&str]) -> Result<Value> {
    use meeseeks_device::computer::{Confirmation, Operation, Query, Response};

    let (agent, operation) = match args {
        ["status", id] => (id, Operation::Status),
        ["read", id, name] => (
            id,
            Operation::Read {
                name: name.to_string(),
            },
        ),
        ["audit", id, rest @ ..] if rest.len() <= 1 => {
            let limit = rest.first().map(|n| n.parse()).transpose()?.unwrap_or(20);
            (id, Operation::Audit { limit })
        }
        _ => bail!("Use computer status AGENT, read AGENT NAME or audit AGENT [N]."),
    };
    let query = Query {
        request: Uuid::new_v4().to_string(),
        agent: agent.parse()?,
        operation,
    };
    let value = exchange(home, query.to_request()?).await?;
    let reply: Confirmation =
        serde_json::from_value(value).map_err(|_| anyhow::anyhow!("Invalid computer reply."))?;
    Ok(match reply.verify(&query)? {
        Response::Status { available, status } => json!({"available":available,"status":status}),
        Response::File { name, text } => json!({"name":name,"text":text}),
        Response::Audit(rows) => serde_json::to_value(rows)?,
    })
}

fn memory_request(args: &[&str]) -> Result<Request> {
    fn owner(id: &str, key: Option<&str>, arguments: Value) -> Result<Request> {
        Ok(Request::MemoryOwner {
            agent: id.parse()?,
            request: key.map(str::to_owned),
            arguments,
        })
    }
    Ok(match args {
        ["set", scope, key, version @ ..] if version.len() <= 1 => {
            let version = version.first().map(|s| s.parse()).transpose()?.unwrap_or(0);
            ensure!(
                !io::stdin().is_terminal(),
                "Pipe the approved note into meeseeks memory set."
            );
            let mut text = String::new();
            io::stdin().take(515).read_to_string(&mut text)?;
            ensure!(text.len() < 515, "Use one line of up to 512 bytes.");
            Request::MemorySet {
                scope: scope.to_string(),
                key: key.to_string(),
                version,
                text,
            }
        }
        ["settings", id] => owner(id, None, json!({"action":"settings"}))?,
        ["capture", id, revision, state @ ("on" | "off")] => owner(
            id,
            None,
            json!({"action":"capture","expected_revision":revision.parse::<i64>()?,"enabled":*state=="on"}),
        )?,
        ["visible", id, rest @ ..] if rest.len() <= 1 => {
            owner(id, None, json!({"action":"list","query":rest.first()}))?
        }
        ["history", id, key] => owner(id, None, json!({"action":"history","key":key}))?,
        ["apply", id, request] => {
            ensure!(
                !io::stdin().is_terminal(),
                "Pipe one memory action into memory apply."
            );
            let args: Value = serde_json::from_reader(io::stdin().take(REQUEST_LIMIT as u64))?;
            owner(id, Some(request), args)?
        }
        ["retire", scope, key, version] => Request::MemoryRetire {
            scope: scope.to_string(),
            key: key.to_string(),
            version: version.parse()?,
        },
        ["index", scope, key, version] => Request::MemoryIndex {
            scope: scope.to_string(),
            key: key.to_string(),
            version: version.parse()?,
        },
        ["search", agent, question] => Request::MemorySearch {
            agent: agent.parse()?,
            question: question.to_string(),
        },
        ["list", scope] => Request::MemoryList {
            scope: scope.to_string(),
        },
        ["recall", agent, question] => Request::MemoryRecall {
            agent: agent.parse()?,
            question: question.to_string(),
        },
        _ => bail!("Check the memory command and arguments with meeseeks help."),
    })
}

async fn start(home: &Path, port: Option<u16>) -> Result<Value> {
    let check = |info: Value| -> Result<Value> {
        if let Some(port) = port {
            ensure!(
                info["https_port"]
                    .as_u64()
                    .is_some_and(|bound| port == 0 || bound == port as u64),
                "The running service does not use the requested HTTPS port. Check status."
            );
        }
        Ok(info)
    };
    if let Ok(info) = exchange(home, Request::Status).await {
        return check(info);
    }
    let mut command = Command::new(std::env::current_exe()?);
    command.args(["serve", "--detached"]);
    if let Some(port) = port {
        command.arg("--https").arg(port.to_string());
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    for _ in 0..100 {
        sleep(Duration::from_millis(40)).await;
        if let Ok(info) = exchange(home, Request::Status).await {
            return check(info);
        }
        if child.try_wait()?.is_some() {
            break;
        }
    }
    bail!("Service did not report ready. Check status or run meeseeks serve for diagnostics.")
}

pub(super) async fn exchange(home: &Path, command: Request) -> Result<Value> {
    let budget = match command {
        Request::Job { wait: true, .. } | Request::Events { follow: true, .. } => {
            LONG_POLL + IO_LIMIT
        }
        Request::Stop => IO_LIMIT * 2,
        // The isolated service gets 15 seconds to finish and close its socket.
        Request::ComputerTool { .. } => Duration::from_secs(20),
        Request::MemoryIndex { .. } => Duration::from_secs(25),
        _ => IO_LIMIT,
    };
    let mut socket = timeout(IO_LIMIT, UnixStream::connect(home.join("core.sock")))
        .await?
        .context("Cannot connect. Run meeseeks start for this profile.")?;
    authenticate(&socket)?;
    timeout(IO_LIMIT, send(&mut socket, &command, REQUEST_LIMIT)).await??;
    let reply: Response = timeout(budget, receive(&mut socket, RESPONSE_LIMIT))
        .await
        .context("Service response timed out.")??;
    reply.map_err(anyhow::Error::msg)
}

async fn submit(
    home: &Path,
    agent: Option<Agent>,
    id: Option<&str>,
    prompt: String,
) -> Result<Value> {
    ensure!(!prompt.trim().is_empty(), "Enter a message.");
    let request = id
        .map(String::from)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    if id.is_none() {
        eprintln!("Request {request}");
    }
    let roster: Roster = serde_json::from_value(exchange(home, Request::Roster).await?)?;
    let agent = agent.unwrap_or(roster.main);
    let command = if agent == roster.main {
        Request::submission_with_agent_tools(agent, request, prompt, None)
    } else {
        Request::submission(agent, request, prompt, None)
    };
    let command = if matches!(
        &command,
        Request::Submit {
            reminder_tools: true,
            ..
        }
    ) {
        let settings = exchange(
            home,
            Request::MemoryOwner {
                agent,
                request: None,
                arguments: json!({"action":"settings"}),
            },
        )
        .await?;
        let capture: meeseeks::memory::Capture =
            serde_json::from_value(settings["capture"].clone())?;
        // Older servers offered memory settings before advertising newer tools.
        let version = settings["context_version"]
            .as_u64()
            .and_then(|v| v.try_into().ok())
            .unwrap_or(1);
        command
            .with_context(meeseeks_device::context::Grant {
                version,
                capture_revision: capture.enabled.then_some(capture.revision),
                roster_revision: None,
                capability_revision: settings["context_revision"].as_i64(),
            })
            .with_delegation(&roster)
    } else {
        command
    };
    exchange(home, command).await.context(
        "If delivery is uncertain, repeat submit with the same agent, --id and exact message.",
    )
}

async fn wait(home: &Path, id: i64, agent: Option<Agent>) -> Result<()> {
    loop {
        let job: Job = serde_json::from_value(
            exchange(
                home,
                Request::Job {
                    id,
                    agent,
                    wait: true,
                },
            )
            .await?,
        )?;
        ensure!(
            agent.is_none_or(|a| a == job.agent),
            "This job belongs to another agent."
        );
        match job.status.as_str() {
            "queued" | "running" => continue,
            "complete" => {
                print!("{}", job.output);
                io::stdout().flush()?;
                return Ok(());
            }
            _ => bail!("Job {id} {}. {}", job.status, job.output),
        }
    }
}

async fn events(home: &Path, mut after: i64, follow: bool) -> Result<()> {
    loop {
        let batch: Vec<Event> =
            serde_json::from_value(exchange(home, Request::Events { after, follow }).await?)?;
        for event in &batch {
            ensure!(
                after.checked_add(1) == Some(event.seq),
                "Gap in events after {after}."
            );
            writeln!(io::stdout(), "{}", serde_json::to_string(event)?)?;
            after = event.seq;
        }
        if !follow && batch.len() < PAGE as usize {
            return Ok(());
        }
    }
}

pub async fn chat(home: &Path, agent: Option<Agent>) -> Result<()> {
    private_home(home)?;
    let roster: Roster = serde_json::from_value(exchange(home, Request::Roster).await?)?;
    let agent = agent.unwrap_or(roster.main);
    let identity = roster
        .profile(agent)
        .filter(|a| !a.archived)
        .context("Unknown or archived agent.")?;
    let jobs = exchange(home, Request::Jobs { agent: Some(agent) }).await?;
    let tty = io::stdin().is_terminal();
    if tty {
        println!(
            "{} · {} · attached · /jobs, /show N or /exit",
            identity.name, identity.role
        );
        if let Some(id) = jobs
            .as_array()
            .and_then(|rows| rows.iter().find(|j| j["agent"] == agent.id()))
            .and_then(|j| j["id"].as_i64())
        {
            let job: Job = serde_json::from_value(
                exchange(
                    home,
                    Request::Job {
                        id,
                        agent: Some(agent),
                        wait: false,
                    },
                )
                .await?,
            )?;
            ensure!(job.agent == agent, "This job belongs to another agent.");
            println!("Last job {id} · {}", job.status);
            if !job.output.is_empty() {
                println!("{}", job.output.trim_end());
            }
        }
    }
    let mut lines = io::stdin().lock().lines();
    loop {
        if tty {
            print!("\nYou › ");
            io::stdout().flush()?;
        }
        let Some(line) = lines.next() else {
            return Ok(());
        };
        let line = line?;
        let result = match line.trim() {
            "" => continue,
            "/exit" | "/quit" => return Ok(()),
            "/status" => exchange(home, Request::Status)
                .await
                .map(|v| println!("{v}")),
            "/jobs" => exchange(home, Request::Jobs { agent: Some(agent) })
                .await
                .map(|v| println!("{v}")),
            s if s.starts_with("/show ") => match s[6..].trim().parse() {
                Ok(id) => wait(home, id, Some(agent)).await,
                Err(_) => Err(anyhow::anyhow!("Use /show N with a job number.")),
            },
            s if s.starts_with('/')
                && meeseeks_device::recall::question(s).is_none()
                && meeseeks_device::reminder::body(s).is_none() =>
            {
                Err(anyhow::anyhow!(
                    "Use /jobs, /show N, /recall, /remind or /exit."
                ))
            }
            _ => {
                let receipt = submit(home, Some(agent), None, line).await?;
                let id = receipt["id"].as_i64().context("Missing job ID.")?;
                eprintln!("Job {id} · closing this client leaves the job running.");
                wait(home, id, Some(agent)).await
            }
        };
        if tty && let Err(error) = &result {
            eprintln!("{error:#}");
        } else {
            result?;
        }
    }
}
