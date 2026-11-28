//! No credentials are retained here. Cancellation and the decision to save an account are
//! mutually exclusive under the same short lock; the network wait holds no lock.
use k0t1k_core::i18n::tr;
use tokio::sync::watch;

use crate::error::{AppError, CommandResult};

#[derive(Default)]
pub(crate) struct ElybyFlow {
    last_id: u64,
    pending: Option<Attempt>,
}

struct Attempt {
    id: u64,
    running: bool,
    cancel: watch::Sender<bool>,
}

pub(super) fn cancelled() -> AppError {
    AppError::new(tr(
        "ely.by sign-in was cancelled",
        "Вход через ely.by отменён",
    ))
}

fn already_running() -> AppError {
    AppError::new(tr(
        "An ely.by sign-in is already in progress",
        "Вход через ely.by уже выполняется",
    ))
}

impl ElybyFlow {
    pub(crate) fn is_active(&self) -> bool { self.pending.is_some() }

    pub(super) fn reserve(&mut self) -> CommandResult<u64> {
        if self.pending.is_some() {
            return Err(already_running());
        }
        self.last_id = self
            .last_id
            .checked_add(1)
            .ok_or_else(|| AppError::new("Sign-in attempt ID exhausted"))?;
        self.pending = Some(Attempt {
            id: self.last_id,
            running: false,
            cancel: watch::channel(false).0,
        });
        Ok(self.last_id)
    }

    pub(super) fn start(&mut self, id: u64) -> CommandResult<watch::Receiver<bool>> {
        let pending = self
            .pending
            .as_mut()
            .filter(|p| p.id == id)
            .ok_or_else(cancelled)?;
        if pending.running {
            return Err(already_running());
        }
        pending.running = true;
        Ok(pending.cancel.subscribe())
    }

    /// True only when this exact attempt has now been stopped and cannot save an account.
    pub(super) fn cancel(&mut self, id: u64) -> bool {
        if let Some(p) = self.pending.take_if(|p| p.id == id) {
            p.cancel.send_replace(true);
            return true;
        }
        false
    }

    pub(super) fn finish<T>(
        &mut self,
        id: u64,
        commit: impl FnOnce() -> CommandResult<T>,
    ) -> CommandResult<T> {
        self.pending
            .take_if(|p| p.id == id && p.running)
            .ok_or_else(cancelled)?;
        commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_before_or_during_post_never_commits_or_affects_the_next_attempt() {
        let mut flow = ElybyFlow::default();
        let first = flow.reserve().unwrap();
        assert!(flow.cancel(first));
        assert!(flow.start(first).is_err());
        let second = flow.reserve().unwrap();
        let signal = flow.start(second).unwrap();
        assert!(flow.start(second).is_err());
        assert!(flow.reserve().is_err());
        assert!(flow.cancel(second));
        assert!(*signal.borrow());
        let third = flow.reserve().unwrap();
        let live = flow.start(third).unwrap();
        assert!(!flow.cancel(second));
        assert!(
            flow.finish(second, || -> CommandResult<()> {
                panic!("cancelled response must not save")
            })
            .is_err()
        );
        assert!(!*live.borrow());
        let mut saves = 0;
        flow.finish(third, || {
            saves += 1;
            Ok(())
        })
        .unwrap();
        assert!(
            !flow.cancel(third),
            "an already committed success is not a cancellation"
        );
        assert!(
            flow.finish(third, || {
                saves += 1;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(saves, 1);
    }

    #[test]
    fn failed_attempt_or_two_factor_challenge_does_not_hold_the_slot() {
        let mut flow = ElybyFlow::default();
        let failed = flow.reserve().unwrap();
        flow.start(failed).unwrap();
        assert!(
            flow.finish(failed, || -> CommandResult<()> {
                Err(AppError::new("provider unavailable"))
            })
            .is_err()
        );
        let challenge = flow.reserve().unwrap();
        flow.start(challenge).unwrap();
        flow.finish(challenge, || Ok(())).unwrap();
        assert!(flow.reserve().is_ok());
    }
}
