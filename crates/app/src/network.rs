//! Observe the system route without opening a connection or polling a host.
use block2::{Block, RcBlock};
use dispatch2::DispatchQueue;
use objc2::{rc::Retained, runtime::AnyObject};

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_path_monitor_create() -> *mut AnyObject;
    fn nw_path_monitor_set_queue(monitor: &AnyObject, queue: &DispatchQueue);
    fn nw_path_monitor_set_update_handler(
        monitor: &AnyObject,
        handler: &Block<dyn Fn(*mut AnyObject)>,
    );
    fn nw_path_monitor_start(monitor: &AnyObject);
    fn nw_path_monitor_cancel(monitor: &AnyObject);
    fn nw_path_get_status(path: *mut AnyObject) -> u32;
}

pub struct Monitor(Retained<AnyObject>);

impl Monitor {
    pub fn start(update: impl Fn(bool) + Send + Sync + 'static) -> Option<Self> {
        const SATISFIED: u32 = 1;
        let queue = DispatchQueue::new("com.kocherev.meeseeks.path", None);
        let handler = RcBlock::new(move |path: *mut AnyObject| {
            // SAFETY: Network lends the path for this callback only.
            update(unsafe { nw_path_get_status(path) } == SATISFIED);
        });
        // SAFETY: create returns a retained Objective-C object or null. The monitor
        // retains the serial queue and copies the block before either can escape.
        unsafe {
            let monitor = Retained::from_raw(nw_path_monitor_create())?;
            nw_path_monitor_set_queue(&monitor, &queue);
            nw_path_monitor_set_update_handler(&monitor, &handler);
            nw_path_monitor_start(&monitor);
            Some(Self(monitor))
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: the retained monitor is released only after cancellation.
        unsafe { nw_path_monitor_cancel(&self.0) }
    }
}

#[cfg(test)]
#[test]
fn native_monitor_reports_the_initial_path_and_releases_the_handler() {
    let (tx, rx) = std::sync::mpsc::channel();
    let monitor = Monitor::start(move |usable| {
        let _ = tx.send(usable);
    })
    .unwrap();
    let limit = std::time::Duration::from_secs(3);
    rx.recv_timeout(limit).unwrap();
    drop(monitor);
    while let Ok(_path) = rx.recv_timeout(limit) {}
    assert!(matches!(
        rx.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
}
