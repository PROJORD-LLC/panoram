//! How many sentences this computer handled with no request to Projord's AI: the ones the router
//! decided here (local_router.rs, or router.rs's plain commands and follow-ups) and the requests
//! answered exactly with no model (exact/). Projord counts them beside its own models' requests,
//! for the share of Panoram's work that never reaches a server.
//!
//! Only the two numbers leave this computer, never what was said. They ride on the next request
//! to Projord's relay (llm.rs `post_json`), in an `x-projord-local` header, so they never cost a
//! request of their own and go only with a signed-in request. A count the relay didn't take (no
//! answer, or not 2xx) is put back for the next request; the header's id makes a retry count once.

use std::sync::atomic::{AtomicU64, Ordering};

static ROUTER: AtomicU64 = AtomicU64::new(0);
static EXACT: AtomicU64 = AtomicU64::new(0);

/// What was handled on this computer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Local {
    /// A sentence the router decided here, with no request sent.
    Router,
    /// A request answered exactly, with no model.
    Exact,
}

/// Counts one sentence handled on this computer.
pub fn count_local(what: Local) {
    match what {
        Local::Router => &ROUTER,
        Local::Exact => &EXACT,
    }
    .fetch_add(1, Ordering::Relaxed);
}

/// Counts taken off for one request: its header, or back to the totals with [`LocalCounts::put_back`].
#[derive(Debug, PartialEq)]
pub struct LocalCounts {
    id: String,
    router: u64,
    exact: u64,
}

/// Takes the counts so far for a request to the relay, or `None` when there are none.
pub fn take_local() -> Option<LocalCounts> {
    let router = ROUTER.swap(0, Ordering::Relaxed);
    let exact = EXACT.swap(0, Ordering::Relaxed);
    (router + exact > 0).then(|| LocalCounts { id: uuid::Uuid::new_v4().simple().to_string(), router, exact })
}

impl LocalCounts {
    pub const HEADER: &'static str = "x-projord-local";

    /// The header's value: `id=<32 hex>;router=<n>;exact=<n>` (projord-accounts worker/ai-share.js).
    pub fn value(&self) -> String {
        format!("id={};router={};exact={}", self.id, self.router, self.exact)
    }

    /// The relay didn't take them: they go with the next request.
    pub fn put_back(self) {
        ROUTER.fetch_add(self.router, Ordering::Relaxed);
        EXACT.fetch_add(self.exact, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_go_once_or_come_back() {
        // The only test touching these totals, so nothing else runs between the steps.
        let _ = take_local();
        assert_eq!(take_local(), None);
        count_local(Local::Router);
        count_local(Local::Router);
        count_local(Local::Exact);
        let taken = take_local().expect("counts");
        assert!(taken.value().ends_with(";router=2;exact=1"), "{}", taken.value());
        assert!(taken.value().starts_with("id=") && taken.id.len() == 32);
        assert_eq!(take_local(), None);
        taken.put_back();
        count_local(Local::Exact);
        let again = take_local().expect("put back");
        assert_eq!((again.router, again.exact), (2, 2));
    }
}
