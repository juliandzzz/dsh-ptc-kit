//! Cooperative cancellation scoped to one native worker request.

use std::cell::RefCell;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

thread_local! {
    static ACTIVE: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// Install a request flag on a reused worker thread; always restore the previous scope.
pub fn scope<T>(flag: Arc<AtomicBool>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Arc<AtomicBool>>);

    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.replace(self.0.take());
        }
    }

    let _restore = Restore(ACTIVE.replace(Some(flag)));
    run()
}

pub(crate) fn flag() -> Option<Arc<AtomicBool>> {
    ACTIVE.with_borrow(Clone::clone)
}

pub(crate) fn cancelled() -> bool {
    ACTIVE.with_borrow(|flag| is_set(flag.as_deref()))
}

pub(crate) fn is_set(flag: Option<&AtomicBool>) -> bool {
    flag.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

pub(crate) fn parse(parser: &mut tree_sitter::Parser, source: &str) -> Option<tree_sitter::Tree> {
    let Some(flag) = flag() else {
        return parser.parse(source, None);
    };
    if is_set(Some(&flag)) {
        return None;
    }
    let bytes = source.as_bytes();
    let mut progress = |_: &tree_sitter::ParseState| {
        if is_set(Some(&flag)) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let options = tree_sitter::ParseOptions::new().progress_callback(&mut progress);
    parser.parse_with_options(
        &mut |offset, _| bytes.get(offset..).unwrap_or_default(),
        None,
        Some(options),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_requests_do_not_share_cancellation_state() {
        let cancelled_request = Arc::new(AtomicBool::new(true));
        scope(cancelled_request, || {
            assert!(cancelled());
            std::thread::spawn(|| assert!(!cancelled())).join().unwrap();
        });
        assert!(!cancelled());
        scope(Arc::new(AtomicBool::new(false)), || assert!(!cancelled()));
    }
}
