//! Tool results can survive a restart or compaction in the provider context.
//! Before resuming, discard only contexts with a source the agent has lost.
use super::*;
use meeseeks::ledger::LibrarySource;
use meeseeks_device::roster::Roster;

impl Library {
    async fn reconcile(&mut self, ledger: &mut Ledger, roster: &Roster) -> Result<()> {
        for (agent, sources) in ledger.library_sources().await? {
            let profile = roster.profile(agent);
            let active = profile.is_some_and(|p| !p.archived);
            let access = if active && self.configured {
                self.feeds.access(agent).await.ok()
            } else {
                None
            };
            let grants = access
                .as_ref()
                .map(|a| a.capabilities())
                .unwrap_or_default();
            let entries = if active
                && sources
                    .iter()
                    .any(|s| matches!(s, LibrarySource::Skill { .. }))
            {
                self.skills.list(agent, &grants).await?
            } else {
                Vec::new()
            };
            if !active
                || !sources.iter().all(|source| match source {
                    LibrarySource::Management => agent == roster.main,
                    LibrarySource::Feed { id } => access
                        .as_ref()
                        .is_some_and(|a| a.feeds.iter().any(|feed| &feed.id == id)),
                    LibrarySource::Skill { id, version } => {
                        entries.iter().any(|e| &e.id == id && &e.version == version)
                    }
                })
            {
                ledger.detach_library(agent).await?;
            }
        }
        self.pending = false;
        Ok(())
    }
}

impl Store {
    pub(in crate::local::service) async fn reconcile_library(
        &mut self,
        confirmation: Option<(i64, &'static str)>,
    ) -> Result<()> {
        self.library.pending = true;
        self.library
            .reconcile(&mut self.ledger, &self.roster)
            .await?;
        self.protect_context(confirmation).await
    }
}

impl Service {
    pub(in crate::local::service) async fn check_external_policy(
        &self,
        store: &mut Store,
    ) -> Result<()> {
        if store.library.configured || store.library.pending {
            self.refresh_library(store).await?;
        }
        Ok(())
    }

    pub(in crate::local::service) async fn refresh_after_change(
        &self,
        store: &mut Store,
        own_edit: Option<i64>,
    ) -> Result<()> {
        store.library.refresh().await?;
        if store.library.pending {
            let saved =
                "The library change was saved. I will use the new permissions in the next message.";
            store
                .reconcile_library(own_edit.map(|job| (job, saved)))
                .await?;
            self.changed.send_replace(());
        }
        Ok(())
    }
}

/// A stopped service may have missed an external policy change.
pub(crate) async fn check_terminal(profile: &Profile) -> Result<()> {
    if profile
        .db
        .query(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='library_sources'",
            (),
        )
        .await?
        .next()
        .await?
        .is_none()
        || profile
            .db
            .query("SELECT 1 FROM library_sources LIMIT 1", ())
            .await?
            .next()
            .await?
            .is_none()
    {
        return Ok(());
    }
    let mut ledger = Ledger::open(profile.db.clone()).await?;
    let mut library = Library::open(
        profile,
        std::env::var_os("MEESEEKS_CONNECTIONS").map(Into::into),
    )
    .await?;
    library
        .reconcile(&mut ledger, &profile.registry.snapshot().await?)
        .await
}
