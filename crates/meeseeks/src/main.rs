mod codex;
#[cfg(unix)]
mod local;
mod state;
mod turn;

use std::io::{self, BufRead, IsTerminal, Write};

use anyhow::{Context, Result};
use tokio::sync::mpsc;

use codex::Codex;
use state::{Profile, State};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    #[cfg(unix)]
    if !args.is_empty() {
        return local::run(&args).await;
    }
    #[cfg(not(unix))]
    anyhow::ensure!(args.is_empty(), "Service commands require macOS or Linux.");
    let home = Profile::home()?;
    #[cfg(unix)]
    if home.join("core.sock").try_exists()? {
        return local::chat(&home, None).await;
    }
    let profile = Profile::open(&home).await?;
    #[cfg(unix)]
    local::check_terminal(&profile).await?;
    let mut state = profile.main().await?;
    let mut runtime = None;
    let result = chat(&mut state, &mut runtime).await;
    if let Some(codex) = runtime {
        codex.shutdown().await?;
    }
    result
}

async fn chat(state: &mut State, runtime: &mut Option<Codex>) -> Result<()> {
    let notes = meeseeks::memory::Notebook::open(state.db.clone()).await?;
    let interactive = io::stdin().is_terminal();
    let mut retry = None;
    if interactive {
        println!(
            "Meeseeks {} · {} · {} · read-only",
            env!("CARGO_PKG_VERSION"),
            state.identity.name,
            state.identity.role
        );
        println!("Type a message, /status or /exit. Ctrl+C stops a reply.");
    }
    // A blocked terminal read must not hold up shutdown after Ctrl+C.
    let (tx, mut rx) = mpsc::channel(1);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });

    loop {
        if interactive {
            print!("\nYou › ");
            io::stdout().flush()?;
        }
        let line = tokio::select! {
            line = rx.recv() => line,
            _ = tokio::signal::ctrl_c() => break,
        };
        let Some(line) = line else { break };
        let mut line = line?;
        match line.trim() {
            "" => continue,
            "/exit" | "/quit" => break,
            s if meeseeks_device::batch::retired(s) => {
                eprintln!("The lead demo has been retired.");
                continue;
            }
            s if meeseeks_device::reminder::body(s).is_some() => {
                eprintln!("Use meeseeks start to keep reminders running when you close the chat.");
                continue;
            }
            s if meeseeks_device::recall::question(s).is_some() => {
                eprintln!(
                    "Use meeseeks start for /recall. Ordinary chat uses matching local notes."
                );
                continue;
            }
            "/retry" => {
                let Some(previous) = retry.take() else {
                    eprintln!("No stopped message to retry.");
                    continue;
                };
                line = previous;
            }
            "/status" => {
                println!(
                    "{} · {} · read-only",
                    state.identity.name, state.identity.role
                );
                println!("Workspace  {}", state.workspace.display());
                println!(
                    "Thread     {}",
                    state.thread_id.as_deref().unwrap_or("No conversation yet")
                );
                continue;
            }
            _ => (),
        }
        let codex = if let Some(codex) = runtime {
            codex
        } else {
            let codex = runtime.insert(Codex::launch(state)?);
            let saved = state.thread_id.as_deref();
            let id = tokio::select! {
                result = codex.open(state, codex::Mode::Standalone) => result?,
                _ = tokio::signal::ctrl_c() => {
                    eprintln!("Stopped before sending.");
                    break;
                }
            };
            if saved.is_some() && interactive {
                println!("Conversation resumed.");
            }
            let policy = codex::Mode::Standalone.policy(state);
            if state.needs_policy(&policy) {
                state.remember(&id, &policy).await?;
            }
            codex
        };
        let thread = state.thread_id.as_deref().context("Missing thread ID.")?;
        if interactive {
            print!("{} · {} › ", state.identity.name, state.identity.role);
            io::stdout().flush()?;
        }
        let question = notes.prompt(state.agent, &line).await?;
        let input = codex::Input {
            text: &question,
            image: None,
            schema: None,
        };
        let outcome = turn::reply(codex, thread, codex::Mode::Standalone, input, io::stdout().lock(), None, |_| {})
            .await
            .context("Reply incomplete. Check the conversation before retrying. Meeseeks did not resend your message.")?;
        retry = match outcome {
            turn::Outcome::Done(_) | turn::Outcome::Interrupted => None,
            turn::Outcome::Stalled if interactive => {
                eprintln!(
                    "Codex confirmed the stop. Use /retry to send it again or type a new message."
                );
                Some(line)
            }
            turn::Outcome::Stalled => {
                anyhow::bail!("Codex confirmed the stop. No reply. Message not resent.")
            }
        };
    }
    Ok(())
}
