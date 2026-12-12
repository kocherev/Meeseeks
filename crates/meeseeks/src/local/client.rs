use super::*;
use crate::state::State;
use anyhow::bail;
use meeseeks::ledger::{Event, Job};
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::process::Stdio;
use tokio::process::Command;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const HELP: &str = "Meeseeks Core · Chief of Staff
  meeseeks                       Chat locally, attaching if the service is running
  meeseeks login                 Sign in to this profile with ChatGPT
  meeseeks pair DIR              Create a private local test device
  meeseeks devices | revoke ID   List or revoke paired devices
  meeseeks device DIR queue MSG  Save a message offline
  meeseeks device DIR sync | follow | history
  meeseeks start | serve         Start detached or serve in this terminal
  meeseeks status | stop         Inspect the service or stop it while idle
  meeseeks submit [--id ID] [MESSAGE]   Queue one message (or read stdin)
  meeseeks jobs                  List the latest 20 receipts
  meeseeks job N | wait N        Read job details or wait for the answer
  meeseeks events [AFTER] [--follow]    Replay status changes from a cursor";

pub async fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if matches!(&args[..], ["help" | "--help" | "-h"]) {
        println!("{HELP}");
        return Ok(());
    }
    if let ["device", dir, rest @ ..] = &args[..] {
        return device::run(Path::new(dir), rest).await;
    }
    let home = State::home()?;
    private_home(&home)?;
    let home = home.as_path();
    let response = match &args[..] {
        ["pair", dir] => {
            let id = device::create(Path::new(dir), home)?;
            exchange(home, Request::Pair { id }).await?
        }
        ["devices"] => exchange(home, Request::Devices).await?,
        ["revoke", id] => exchange(home, Request::Revoke { id: id.to_string() }).await?,
        ["login"] => {
            let state = State::open(home).await?;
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
        ["start"] => start(home).await?,
        ["serve"] => return service::serve(home).await,
        ["serve", "--detached"] => {
            rustix::process::setsid()?;
            return service::serve(home).await;
        }
        ["status"] => exchange(home, Request::Status).await?,
        ["stop"] => exchange(home, Request::Stop).await?,
        ["jobs"] => exchange(home, Request::Jobs).await?,
        ["job", id] => {
            exchange(
                home,
                Request::Job {
                    id: id.parse()?,
                    wait: false,
                },
            )
            .await?
        }
        ["wait", id] => return wait(home, id.parse()?).await,
        ["events"] => return events(home, 0, false).await,
        ["events", "--follow"] => return events(home, 0, true).await,
        ["events", after] => return events(home, after.parse()?, false).await,
        ["events", after, "--follow"] => return events(home, after.parse()?, true).await,
        ["submit", rest @ ..] => {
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
            submit(home, id, prompt).await?
        }
        _ => bail!("{HELP}"),
    };
    println!("{response}");
    Ok(())
}

async fn start(home: &Path) -> Result<Value> {
    if let Ok(info) = exchange(home, Request::Status).await {
        return Ok(info);
    }
    let mut child = Command::new(std::env::current_exe()?)
        .args(["serve", "--detached"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    for _ in 0..100 {
        sleep(Duration::from_millis(40)).await;
        if let Ok(info) = exchange(home, Request::Status).await {
            return Ok(info);
        }
        if child.try_wait()?.is_some() {
            break;
        }
    }
    bail!("Service did not report ready. Check status or run meeseeks serve for diagnostics.")
}

async fn exchange(home: &Path, command: Request) -> Result<Value> {
    let budget = match command {
        Request::Job { wait: true, .. } | Request::Events { follow: true, .. } => {
            LONG_POLL + IO_LIMIT
        }
        Request::Stop => IO_LIMIT * 2,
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

async fn submit(home: &Path, id: Option<&str>, prompt: String) -> Result<Value> {
    ensure!(!prompt.trim().is_empty(), "Enter a message.");
    let request = id
        .map(String::from)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    if id.is_none() {
        eprintln!("Request {request}");
    }
    exchange(home, Request::Submit { request, prompt })
        .await
        .context("If delivery is uncertain, repeat submit with the same --id and exact message.")
}

async fn wait(home: &Path, id: i64) -> Result<()> {
    loop {
        let job: Job =
            serde_json::from_value(exchange(home, Request::Job { id, wait: true }).await?)?;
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

pub async fn chat(home: &Path) -> Result<()> {
    private_home(home)?;
    let jobs = exchange(home, Request::Jobs).await?;
    let tty = io::stdin().is_terminal();
    if tty {
        println!("Chief of Staff · attached · /jobs, /show N or /exit");
        if let Some(id) = jobs[0]["id"].as_i64() {
            let job: Job =
                serde_json::from_value(exchange(home, Request::Job { id, wait: false }).await?)?;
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
            "/jobs" => exchange(home, Request::Jobs).await.map(|v| println!("{v}")),
            s if s.starts_with("/show ") => match s[6..].trim().parse() {
                Ok(id) => wait(home, id).await,
                Err(_) => Err(anyhow::anyhow!("Use /show N with a job number.")),
            },
            s if s.starts_with('/') => Err(anyhow::anyhow!("Use /jobs, /show N or /exit.")),
            _ => {
                let receipt = submit(home, None, line).await?;
                let id = receipt["id"].as_i64().context("Missing job ID.")?;
                eprintln!("Job {id} · closing this client leaves the job running.");
                wait(home, id).await
            }
        };
        if tty && let Err(error) = &result {
            eprintln!("{error:#}");
        } else {
            result?;
        }
    }
}
