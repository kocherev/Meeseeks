//! Native alert permission, device registration and tap routing.
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

pub enum Event {
    Registered(String),
    OpenJob(Destination),
    Denied,
    Unavailable,
}

static EMIT: OnceLock<Box<dyn Fn(Event) + Send + Sync>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);

fn emit(event: Event) {
    if let Some(handler) = EMIT.get() {
        handler(event);
    }
}

#[derive(Debug, PartialEq)]
pub struct Destination {
    pub job: i64,
    pub route: String,
}

fn destination(click: &rune_notify::Click) -> Option<Destination> {
    let job = click.get("job")?.parse().ok().filter(|id| *id > 0)?;
    let route = click.get("route")?;
    (route.len() == 64 && route.bytes().all(|c| c.is_ascii_hexdigit())).then(|| Destination {
        job,
        route: route.to_owned(),
    })
}

/// Install before Rune launches so a cold-start tap reaches the first conversation.
pub fn install(on_event: impl Fn(Event) + Send + Sync + 'static) -> Result<(), &'static str> {
    EMIT.set(Box::new(on_event))
        .map_err(|_| "Notifications already initialized.")?;
    rune_notify::on_click(|click| {
        if let Some(link) = destination(&click) {
            #[cfg(target_os = "macos")]
            dispatch2::DispatchQueue::main().exec_async(rune_notify::bring_to_front);
            emit(Event::OpenJob(link));
        }
    });
    Ok(())
}

/// An opt-out must also clear the device's registration on the server.
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Release);
    if enabled {
        rune_notify::request_permission(|permission| authorized(permission, false));
    }
}

/// Check for system settings changes without opening a permission dialog.
pub fn resume(ready: bool) {
    if ENABLED.load(Ordering::Acquire) {
        rune_notify::permission(move |permission| authorized(permission, ready));
    }
}

fn authorized(permission: rune_notify::Permission, ready: bool) {
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    if permission.is_allowed() {
        if ready {
            return;
        }
        #[cfg(target_os = "ios")]
        rune::ios::register_remote_notifications();
        #[cfg(target_os = "macos")]
        dispatch2::DispatchQueue::main().exec_async(mac::register);
    } else if permission == rune_notify::Permission::Denied {
        if ENABLED.swap(false, Ordering::AcqRel) {
            emit(Event::Denied);
        }
    } else if permission != rune_notify::Permission::NotDetermined {
        emit(Event::Unavailable);
    }
}

pub fn token(result: Result<Vec<u8>, String>) {
    // A permission dialog or APNs registration may complete after sign-out.
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    match result {
        Ok(bytes) if !bytes.is_empty() => {
            use std::fmt::Write;
            let mut hex = String::with_capacity(bytes.len() * 2);
            for byte in bytes {
                let _ = write!(hex, "{byte:02x}");
            }
            emit(Event::Registered(hex));
        }
        _ => emit(Event::Unavailable),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use objc2::{
        class, ffi, msg_send,
        runtime::{AnyClass, AnyObject, Imp, Sel},
        sel,
    };
    use objc2_foundation::NSData;

    extern "C" fn registered(_: &AnyObject, _: Sel, _: &AnyObject, data: &NSData) {
        let _ = std::panic::catch_unwind(|| token(Ok(data.to_vec())));
    }

    extern "C" fn failed(_: &AnyObject, _: Sel, _: &AnyObject, _: &AnyObject) {
        let _ = std::panic::catch_unwind(|| token(Err(String::new())));
    }

    fn attach(class: &AnyClass) -> bool {
        // Rune's macOS delegate owns the event loop. Add only the two optional,
        // absent APNs selectors. Never replace a delegate or an existing method.
        let success = sel!(application:didRegisterForRemoteNotificationsWithDeviceToken:);
        let failure = sel!(application:didFailToRegisterForRemoteNotificationsWithError:);
        if class.instance_method(success).is_some() || class.instance_method(failure).is_some() {
            return false;
        }
        let class = std::ptr::from_ref(class).cast_mut();
        // SAFETY: both AppKit methods take self, selector and two non-null objects
        // and return void. The Objective-C runtime stores IMPs with erased types.
        unsafe {
            let ok: Imp = std::mem::transmute(registered as extern "C" fn(_, _, _, _));
            let err: Imp = std::mem::transmute(failed as extern "C" fn(_, _, _, _));
            ffi::class_addMethod(class, success, ok, c"v@:@@".as_ptr()).as_bool()
                && ffi::class_addMethod(class, failure, err, c"v@:@@".as_ptr()).as_bool()
        }
    }

    pub(super) fn register() {
        static ATTACHED: OnceLock<bool> = OnceLock::new();
        if !ENABLED.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: executed on the main queue after Rune creates NSApplication.
        // AppKit owns both the application and its current delegate for this call.
        unsafe {
            let app: &AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let delegate: Option<&AnyObject> = msg_send![app, delegate];
            if let Some(delegate) = delegate
                && delegate.class().name() == c"WinitApplicationDelegate"
                && *ATTACHED.get_or_init(|| attach(delegate.class()))
            {
                let _: () = msg_send![app, registerForRemoteNotifications];
            } else {
                emit(Event::Unavailable);
            }
        }
    }

    #[test]
    fn delegate_forwards_token_and_ignores_late_callbacks_after_opt_out() {
        use objc2::{rc::Retained, runtime::ClassBuilder};
        let class = ClassBuilder::new(c"MeeseeksTestNotificationDelegate", class!(NSObject))
            .unwrap()
            .register();
        assert!(attach(class));
        assert!(!attach(class));
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(
            EMIT.set(Box::new(move |event| {
                let _ = tx.send(event);
            }))
            .is_ok()
        );
        ENABLED.store(true, Ordering::Release);
        let bytes = NSData::with_bytes(&[0x0a, 0x00, 0xff]);
        // SAFETY: the synthetic delegate owns both selectors. They ignore
        // the application and error arguments and only read the NSData bytes.
        unsafe {
            let fake: Retained<AnyObject> = msg_send![class, new];
            let _: () = msg_send![&*fake, application: &*fake, didRegisterForRemoteNotificationsWithDeviceToken: &*bytes];
            assert!(matches!(rx.try_recv(), Ok(Event::Registered(token)) if token == "0a00ff"));
            let _: () = msg_send![&*fake, application: &*fake, didFailToRegisterForRemoteNotificationsWithError: &*fake];
            assert!(matches!(rx.try_recv(), Ok(Event::Unavailable)));
            authorized(rune_notify::Permission::Allowed, true);
            assert!(rx.try_recv().is_err());
            authorized(rune_notify::Permission::Denied, true);
            assert!(matches!(rx.try_recv(), Ok(Event::Denied)));
            let _: () = msg_send![&*fake, application: &*fake, didRegisterForRemoteNotificationsWithDeviceToken: &*bytes];
            assert!(
                rx.try_recv().is_err(),
                "A stale APNs token escaped after permission was revoked."
            );
            ENABLED.store(true, Ordering::Release);
            set_enabled(false);
            let _: () = msg_send![&*fake, application: &*fake, didRegisterForRemoteNotificationsWithDeviceToken: &*bytes];
            assert!(rx.try_recv().is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn taps_require_the_pairing_route_and_a_positive_job_number() {
        let mut click = rune_notify::Click::default();
        assert_eq!(destination(&click), None);
        let route = "2".repeat(64);
        for bad in [
            "0",
            "-1",
            "job/7",
            "https://example.invalid",
            "999999999999999999999",
        ] {
            click.info = vec![("job".into(), bad.into()), ("route".into(), route.clone())];
            assert_eq!(destination(&click), None);
        }
        click.info = vec![("job".into(), "42".into())];
        assert_eq!(
            destination(&click),
            None,
            "A tap from a previous pairing could open job 42 here"
        );
        click.info.push(("route".into(), route.clone()));
        assert_eq!(destination(&click), Some(Destination { job: 42, route }));
    }
}
