//! Run outside the database lock. A caller disconnect must close the worker
//! socket before the reservation settles, even if the provider keeps talking.
use super::*;
use meeseeks::computer::{Abort, Dispatch, Reply, Ticket};
use tokio::sync::watch;

pub(super) struct Run<'a> {
    pub thread: &'a str,
    pub turn: &'a str,
    pub job: i64,
    pub cancel: watch::Sender<bool>,
    pub changes: watch::Receiver<()>,
    pub socket: &'a mut UnixStream,
}

impl Run<'_> {
    async fn authorized(&self, service: &Service, store: &mut Store) -> bool {
        service
            .computer_turn(store, self.thread, self.turn)
            .await
            .is_ok_and(|job| job.id == self.job)
            && store.computer.installation.available
    }

    fn connected(&self) -> bool {
        // The private client sends one request and holds both halves open until the reply.
        matches!(self.socket.try_read(&mut [0]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
    }

    async fn wait(&mut self, service: &Service, work: Dispatch) -> Result<Reply, Abort> {
        if *self.cancel.borrow() || self.cancel.is_closed() || !self.connected() {
            return Err(Abort::Cancelled);
        }
        let result = work.run();
        tokio::pin!(result);
        let mut extra = [0];
        loop {
            tokio::select! {
                biased;
                _ = self.socket.read(&mut extra) => return Err(Abort::Cancelled),
                // Subscribing here would keep a finished model turn alive.
                _ = self.cancel.closed() => return Err(Abort::Cancelled),
                _ = self.changes.changed() => {
                    let mut store = service.store.lock().await;
                    if !self.authorized(service, &mut store).await {
                        return Err(Abort::Cancelled);
                    }
                }
                outcome = &mut result => return outcome.map_err(|_| Abort::Uncertain),
            }
        }
    }

    pub(super) async fn dispatch(
        mut self,
        service: &Service,
        ticket: Ticket,
        work: Dispatch,
    ) -> Result<Value> {
        let outcome = self.wait(service, work).await;
        let mut store = service.store.lock().await;
        let reply = match outcome {
            Ok(reply)
                if self.authorized(service, &mut store).await
                    && self.connected()
                    && !self.cancel.is_closed()
                    && !*self.cancel.borrow() =>
            {
                reply
            }
            Err(Abort::Uncertain) => {
                store
                    .computer
                    .workspace
                    .abort(&ticket, Abort::Uncertain)
                    .await?;
                return Ok(rejected(
                    "The computer did not return a valid result. No files were saved. Check status before starting new work.",
                ));
            }
            _ => {
                store
                    .computer
                    .workspace
                    .abort(&ticket, Abort::Cancelled)
                    .await?;
                return Ok(rejected("The run was cancelled. No files were saved."));
            }
        };
        let receipt = store.computer.workspace.commit(&ticket, &reply).await?;
        message(json!({
            "ok":receipt.phase==Phase::Committed, "receipt":receipt,
            "stdout":reply.stdout(),"stderr":reply.stderr(),
        }))
    }
}
