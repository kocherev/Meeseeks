//! Native sources feed the same draft and guarded send path as a file from disk.
use super::native::{host, update};
use crate::{chat::Chat, help::Help};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject,
};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSObject, NSObjectProtocol, NSString};
use objc2_ui_kit::*;
use std::{
    cell::{Cell, OnceCell},
    io::{Read, Write},
    ptr::NonNull,
};

pub(super) fn install(mtm: MainThreadMarker, button: &UIButton, origin: u64) {
    let action = |title: &str, icon: &str, run: fn(MainThreadMarker, u64)| {
        let handler = RcBlock::new(move |_: NonNull<UIAction>| run(mtm, origin));
        let image = UIImage::systemImageNamed(&NSString::from_str(icon));
        // SAFETY: UIAction copies the block and invokes it on the main thread.
        unsafe {
            UIAction::actionWithTitle_image_identifier_handler(
                &NSString::from_str(title),
                image.as_deref(),
                None,
                RcBlock::as_ptr(&handler) as *mut _,
                mtm,
            )
            .into_super()
        }
    };
    let mut items = Vec::new();
    if UIImagePickerController::isSourceTypeAvailable(
        UIImagePickerControllerSourceType::Camera,
        mtm,
    ) {
        items.push(action("Camera", "camera.fill", camera));
    }
    items.push(action(
        "Photo Library",
        "photo.on.rectangle",
        |_, origin| choose(origin, library),
    ));
    items.push(action("Choose File", "folder.fill", |_, origin| {
        choose(origin, Chat::choose_attachment)
    }));
    let menu = UIMenu::menuWithChildren(&NSArray::from_retained_slice(&items), mtm);
    button.setMenu(Some(&menu));
    button.setShowsMenuAsPrimaryAction(true);
}

fn choose(origin: u64, action: super::native::Action) {
    update(move |chat, tx| {
        if chat.current(origin) && chat.pending.is_none() {
            action(chat, tx);
        }
    });
}

fn library(chat: &mut Chat, tx: &mut rune::Tx) {
    let origin = chat.routes.generation;
    tx.pick_photos(
        Default::default(),
        move |s: &mut Chat, result, tx| match result {
            Ok(Some(mut photos)) => {
                if let Some(photo) = photos.pop() {
                    prepare(origin, move || {
                        const LIMIT: u64 = 32 * 1024 * 1024;
                        let mut bytes = Vec::new();
                        photo
                            .reader()
                            .ok()?
                            .take(LIMIT + 1)
                            .read_to_end(&mut bytes)
                            .ok()?;
                        if bytes.len() > LIMIT as usize {
                            return None;
                        }
                        UIImage::imageWithData(&NSData::with_bytes(&bytes))
                    });
                }
            }
            Ok(None) => (),
            Err(_) => s.receive_photo(origin, Err(Help::IMAGE), tx),
        },
    );
}

fn prepare(origin: u64, source: impl FnOnce() -> Option<Retained<UIImage>> + Send + 'static) {
    DispatchQueue::new("com.kocherev.meeseeks.photo", None).exec_async(move || {
        let photo = objc2::rc::autoreleasepool(|_| {
            let image = source()?;
            let scaled = image.imageByPreparingThumbnailOfSize(CGSize::new(2048., 2048.))?;
            let data = scaled.jpeg_representation(0.86)?;
            let mut file = tempfile::Builder::new().suffix(".jpg").tempfile().ok()?;
            file.write_all(&data.to_vec()).ok()?;
            Some(file.into_temp_path())
        });
        DispatchQueue::main().exec_async(move || {
            update(move |chat, tx| chat.receive_photo(origin, photo.ok_or(Help::IMAGE), tx))
        });
    });
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MeeseeksCamera"]
    #[ivars = Cell<u64>]
    struct Camera;
    unsafe impl NSObjectProtocol for Camera {}
    unsafe impl UINavigationControllerDelegate for Camera {}
    unsafe impl UIImagePickerControllerDelegate for Camera {
        #[unsafe(method(imagePickerControllerDidCancel:))]
        fn cancel(&self, picker: &UIImagePickerController) {
            picker.dismissViewControllerAnimated_completion(true, None);
        }
        #[unsafe(method(imagePickerController:didFinishPickingMediaWithInfo:))]
        unsafe fn picked(&self, picker: &UIImagePickerController, info: &NSDictionary<NSString, AnyObject>) {
            // SAFETY: UIKit supplies this system key in its image capture result.
            let image = info.objectForKey(unsafe { UIImagePickerControllerOriginalImage })
                .and_then(|object| object.downcast::<UIImage>().ok());
            picker.dismissViewControllerAnimated_completion(true, None);
            prepare(self.ivars().get(), move || image);
        }
    }
);

fn camera(mtm: MainThreadMarker, origin: u64) {
    // The delegate is weak. It must outlive the composer if the user disconnects mid-capture.
    thread_local! { static DELEGATE: OnceCell<Retained<Camera>> = const { OnceCell::new() }; }
    let Some(root) = host(mtm).and_then(|(window, _)| window.rootViewController()) else {
        return;
    };
    if root.presentedViewController().is_some() {
        return;
    }
    let picker = UIImagePickerController::new(mtm);
    picker.setSourceType(UIImagePickerControllerSourceType::Camera);
    DELEGATE.with(|slot| {
        let target = slot.get_or_init(|| {
            let object = Camera::alloc(mtm).set_ivars(Cell::new(origin));
            // SAFETY: NSObject subclass with initialized ivars.
            unsafe { msg_send![super(object), init] }
        });
        target.ivars().set(origin);
        // SAFETY: Camera implements both picker and navigation delegate protocols.
        unsafe { picker.setDelegate(Some(target)) };
    });
    root.presentViewController_animated_completion(&picker, true, None);
}
