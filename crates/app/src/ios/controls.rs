use super::{
    Edits, TAP,
    native::{Action, Model, update},
    visible_range,
};
use crate::{
    character,
    chat::{Chat, Page},
};
use objc2::{
    DefinedClass, Encode, MainThreadMarker, MainThreadOnly, available, class, define_class, ffi,
    msg_send,
    rc::Retained,
    runtime::{AnyProtocol, Bool, ProtocolObject},
    sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSData, NSInvocation, NSMethodSignature, NSObject, NSObjectProtocol, NSString,
};
use objc2_ui_kit::*;
use rune::TextEdit;
use std::{ffi::CStr, ptr::NonNull};

fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

fn label(mtm: MainThreadMarker, view: &UIView, key: &str, name: &str) {
    view.setAccessibilityIdentifier(Some(&NSString::from_str(key)));
    view.setAccessibilityLabel(Some(&NSString::from_str(name)), mtm);
}

fn body_font() -> Retained<UIFont> {
    // SAFETY: the system text style constant is available throughout our deployment range.
    UIFont::preferredFontForTextStyle(unsafe { UIFontTextStyleBody })
}

pub(super) fn line_height() -> f32 {
    // SAFETY: all UIKit access here runs during the main-thread view pass.
    unsafe { body_font().lineHeight() as f32 }
}

fn glass(mtm: MainThreadMarker, radius: f64) -> Retained<UIVisualEffectView> {
    let panel = UIVisualEffectView::new(mtm);
    if available!(ios = 26.0) {
        // SAFETY: the bindings predate these public iOS 26 APIs. Styles use NSInteger,
        // corner radii use CGFloat, and UIKit copies the configured effect on assignment.
        unsafe {
            let effect: Retained<UIVisualEffect> =
                msg_send![class!(UIGlassEffect), effectWithStyle: 0isize];
            let _: () = msg_send![&*effect, setInteractive: true];
            let corners: Retained<NSObject> = msg_send![class!(UICornerConfiguration), capsuleConfigurationWithMaximumRadius: radius];
            let _: () = msg_send![&*panel, setCornerConfiguration: &*corners];
            panel.setEffect(Some(&effect));
        }
    } else {
        let blur = UIBlurEffect::effectWithStyle(UIBlurEffectStyle::SystemMaterial, mtm);
        panel.setEffect(Some(&blur));
        panel.setClipsToBounds(true);
        panel.layer().setCornerRadius(radius);
    }
    panel
}

fn button_config(mtm: MainThreadMarker, prominent: bool) -> Retained<UIButtonConfiguration> {
    let config = if available!(ios = 26.0) {
        // SAFETY: both factory methods are public from iOS 26 and return UIButtonConfiguration.
        unsafe {
            if prominent {
                msg_send![
                    class!(UIButtonConfiguration),
                    prominentGlassButtonConfiguration
                ]
            } else {
                msg_send![class!(UIButtonConfiguration), glassButtonConfiguration]
            }
        }
    } else if prominent {
        UIButtonConfiguration::filledButtonConfiguration(mtm)
    } else {
        UIButtonConfiguration::grayButtonConfiguration(mtm)
    };
    config.setCornerStyle(UIButtonConfigurationCornerStyle::Capsule);
    if prominent {
        config.setBaseBackgroundColor(Some(&UIColor::labelColor()));
        config.setBaseForegroundColor(Some(&UIColor::systemBackgroundColor()));
    } else {
        config.setBaseForegroundColor(Some(&UIColor::labelColor()));
    }
    config
}

fn insets(horizontal: f64) -> NSDirectionalEdgeInsets {
    NSDirectionalEdgeInsets {
        top: 0.,
        leading: horizontal,
        bottom: 0.,
        trailing: horizontal,
    }
}

fn disc(mtm: MainThreadMarker, key: &str, name: &str, symbol: &str) -> Retained<UIButton> {
    // The cutout in one monochrome symbol preserves contrast when UIKit dims a disabled action.
    let button = UIButton::buttonWithType(UIButtonType::System, mtm);
    label(mtm, &button, key, name);
    let config = UIButtonConfiguration::plainButtonConfiguration(mtm);
    config.setBaseForegroundColor(Some(&UIColor::labelColor()));
    config.setContentInsets(insets(0.));
    // SF Symbols uses a font size. At 25pt the arrow circle draws about 32pt across.
    let size = UIImageSymbolConfiguration::configurationWithPointSize(25.);
    config.setPreferredSymbolConfigurationForImage(Some(&size));
    let icon = UIImage::systemImageNamed(&NSString::from_str(symbol));
    config.setImage(icon.as_deref());
    button.setConfiguration(Some(&config));
    button
}

struct Draft {
    panel: Retained<UIVisualEffectView>,
    text: Retained<UITextView>,
    hint: Retained<UILabel>,
    send: Retained<UIButton>,
    edits: Edits,
    measured: std::cell::Cell<f32>,
}

impl Draft {
    fn new(mtm: MainThreadMarker) -> Self {
        let panel = glass(mtm, TAP / 2.);
        let text = UITextView::new(mtm);
        let hint = UILabel::new(mtm);
        let send = disc(mtm, "send", "Send message", "arrow.up.circle.fill");
        let font = body_font();
        text.setFont(Some(&font));
        text.setTextColor(Some(&UIColor::labelColor()));
        text.setBackgroundColor(Some(&UIColor::clearColor()));
        text.setAdjustsFontForContentSizeCategory(true);
        text.setContentInsetAdjustmentBehavior(UIScrollViewContentInsetAdjustmentBehavior::Never);
        text.setShowsVerticalScrollIndicator(false);
        hint.setUserInteractionEnabled(false);
        hint.setIsAccessibilityElement(false, mtm);
        hint.setAdjustsFontForContentSizeCategory(true);
        // SAFETY: both values are valid objects retained by the native label.
        unsafe {
            hint.setFont(Some(&font));
            hint.setTextColor(Some(&UIColor::placeholderTextColor()));
        }
        let content = panel.contentView();
        content.addSubview(&text);
        content.addSubview(&hint);
        content.addSubview(&send);
        Self {
            panel,
            text,
            hint,
            send,
            edits: Edits::default(),
            measured: std::cell::Cell::new(0.),
        }
    }

    fn measure(&self) {
        let width = self.text.bounds().size.width;
        if width <= 0. {
            return;
        }
        let height = self
            .text
            .sizeThatFits(CGSize::new(width, 500.))
            .height
            .ceil() as f32;
        if self.measured.replace(height) != height {
            update(move |chat, _| chat.editor_height = height);
        }
    }

    fn changed(&self) {
        self.hint.setHidden(!self.text.text().is_empty());
        self.measure();
        if self.text.markedTextRange().is_some() {
            self.send.setEnabled(false);
            return;
        }
        // A snapshot arriving before Rune has applied a newer UIKit edit must never
        // replace what the user is typing or move their selection.
        let value = self.text.text().to_string();
        let edit = self.edits.queue();
        update(move |chat, tx| {
            let _keep_pending = edit;
            if chat.latest.paired && chat.draft.text != value {
                chat.draft = TextEdit::new(value);
                chat.changed(tx);
            }
        });
    }

    fn apply(
        &self,
        mtm: MainThreadMarker,
        size: CGSize,
        name: &str,
        value: &str,
        line: f32,
        submit: bool,
    ) {
        let (w, h) = (size.width, size.height);
        label(mtm, &self.text, "message", name);
        self.text.setFrame(rect(0., 0., (w - TAP).max(1.), h));
        let line = f64::from(line);
        let padding = ((TAP - line.ceil()) * 0.5).max(4.);
        self.text.setTextContainerInset(UIEdgeInsets {
            top: padding,
            bottom: padding,
            left: 11.,
            right: 0.,
        });
        self.hint
            .setFrame(rect(16., padding, (w - TAP - 21.).max(0.), line.ceil()));
        self.hint.setText(Some(&NSString::from_str(name)));
        self.send.setFrame(rect(w - TAP, h - TAP, TAP, TAP));
        let composing = self.text.markedTextRange().is_some();
        if self.edits.can_restore(composing) {
            let value = NSString::from_str(value);
            if !self.text.text().isEqualToString(&value) {
                self.text.setText(Some(&value));
            }
        }
        self.hint.setHidden(!self.text.text().is_empty());
        self.send.setEnabled(submit && !composing);
        self.measure();
    }
}

struct SingleLine {
    panel: Retained<UIVisualEffectView>,
    text: Retained<UITextField>,
    pair: Option<Retained<UIButton>>,
    ready: bool,
}

// UIKit forwards these public optional methods on some versions. Foundation can
// invoke them using the protocol's real signature even without a concrete IMP.
fn secure_entry(text: &UITextField) -> Option<bool> {
    let protocol = AnyProtocol::get(c"UITextInputTraits")?;
    let invocation = |selector| {
        if !text.respondsToSelector(selector) {
            return None;
        }
        // SAFETY: the runtime owns this public protocol and its type encodings.
        unsafe {
            let method =
                ffi::protocol_getMethodDescription(protocol, selector, Bool::NO, Bool::YES);
            let types = NonNull::new(method.types.cast_mut())?;
            let signature = NSMethodSignature::signatureWithObjCTypes(types)?;
            let call = NSInvocation::invocationWithMethodSignature(&signature);
            call.setSelector(selector);
            Some((signature, call))
        }
    };
    let (setter, set) = invocation(sel!(setSecureTextEntry:))?;
    let (getter, get) = invocation(sel!(isSecureTextEntry))?;
    if setter.numberOfArguments() != 3
        || getter.numberOfArguments() != 2
        || getter.methodReturnLength() != size_of::<Bool>()
    {
        return None;
    }
    // SAFETY: NSMethodSignature owns the NUL-terminated encodings. Check both
    // scalar slots before Foundation copies from or writes to the live BOOLs.
    unsafe {
        for encoding in [setter.getArgumentTypeAtIndex(2), getter.methodReturnType()] {
            let code = CStr::from_ptr(encoding.as_ptr()).to_str().ok()?;
            if !Bool::ENCODING.equivalent_to_str(code) {
                return None;
            }
        }
        let mut enable = Bool::YES;
        set.setArgument_atIndex(NonNull::from(&mut enable).cast(), 2);
        set.invokeWithTarget(text);
        let mut confirmed = Bool::NO;
        get.invokeWithTarget(text);
        get.getReturnValue(NonNull::from(&mut confirmed).cast());
        Some(confirmed.as_bool())
    }
}

// UITextInputTraits setters are optional. UIKit can forward them without exposing
// a method on UITextField that objc2 can verify. Leave unsupported keyboard hints alone.
fn configure_field(text: &UITextField, secure: bool) -> bool {
    let class = text.class();
    if secure && secure_entry(text) != Some(true) {
        return false;
    }
    let accepts = |key| class.verify_sel::<(isize,), ()>(key).is_ok();
    if accepts(sel!(setAutocorrectionType:)) {
        text.setAutocorrectionType(UITextAutocorrectionType::No);
    }
    if accepts(sel!(setAutocapitalizationType:)) {
        text.setAutocapitalizationType(UITextAutocapitalizationType::None);
    }
    if accepts(sel!(setSpellCheckingType:)) {
        text.setSpellCheckingType(UITextSpellCheckingType::No);
    }
    if accepts(sel!(setSmartQuotesType:)) {
        text.setSmartQuotesType(UITextSmartQuotesType::No);
    }
    if accepts(sel!(setSmartDashesType:)) {
        text.setSmartDashesType(UITextSmartDashesType::No);
    }
    if accepts(sel!(setSmartInsertDeleteType:)) {
        text.setSmartInsertDeleteType(UITextSmartInsertDeleteType::No);
    }
    if accepts(sel!(setReturnKeyType:)) {
        text.setReturnKeyType(if secure {
            UIReturnKeyType::Go
        } else {
            UIReturnKeyType::Search
        });
    }
    true
}

impl SingleLine {
    fn new(mtm: MainThreadMarker, secure: bool) -> Self {
        let panel = glass(mtm, 25.);
        let text = UITextField::new(mtm);
        text.setFont(Some(&body_font()));
        text.setAdjustsFontForContentSizeCategory(true);
        let ready = configure_field(&text, secure);
        text.setEnabled(ready);
        text.setClearButtonMode(UITextFieldViewMode::WhileEditing);
        let content = panel.contentView();
        content.addSubview(&text);
        let pair = secure.then(|| disc(mtm, "pair", "Pair this device", "arrow.right.circle.fill"));
        if let Some(button) = &pair {
            content.addSubview(button);
        }
        Self {
            panel,
            text,
            pair,
            ready,
        }
    }

    fn layout(&self, mtm: MainThreadMarker, size: CGSize, key: &str, name: &str, editable: bool) {
        let editable = editable && self.ready;
        let name = if self.ready {
            name
        } else {
            "Open an invitation file instead"
        };
        let (w, h) = (size.width, size.height);
        let trailing = if let Some(pair) = &self.pair {
            pair.setFrame(rect(w - 48., (h - TAP) * 0.5, TAP, TAP));
            pair.setEnabled(editable && self.text.text().is_some_and(|text| !text.is_empty()));
            52.
        } else {
            10.
        };
        label(mtm, &self.text, key, name);
        self.text
            .setFrame(rect(16., 0., (w - 16. - trailing).max(1.), h));
        self.text.setPlaceholder(Some(&NSString::from_str(name)));
        self.text.setEnabled(editable);
    }

    fn changed(&self) {
        let value = self.text.text();
        if let Some(button) = &self.pair {
            button.setEnabled(value.is_some_and(|text| !text.is_empty()));
        } else if self.text.markedTextRange().is_none() {
            let query = value.map(|text| text.to_string()).unwrap_or_default();
            update(move |chat, tx| {
                if chat.page == Page::Search && chat.query.text != query {
                    chat.query = TextEdit::new(query);
                    chat.query_changed(tx);
                }
            });
        }
    }

    fn submit(&self) {
        if !self.ready || self.text.markedTextRange().is_some() {
            return;
        }
        self.text.resignFirstResponder();
        if self.pair.is_some() {
            let Some(secret) = self.text.text() else {
                return;
            };
            self.text.setText(None);
            let value = secret.to_string();
            update(move |chat, _| {
                if chat.latest.paired || chat.pairing {
                    return;
                }
                if value.len() > meeseeks_device::REQUEST_LIMIT {
                    chat.error = Some(crate::help::Help::new(
                        "That invite is too long",
                        "Paste only the invitation text.",
                    ));
                    return;
                }
                chat.invite = TextEdit::new(value).secure();
                chat.pair();
            });
        } else {
            self.changed();
            update(|chat, _| {
                if chat.page == Page::Search {
                    chat.search_history();
                }
            });
        }
    }
}

enum Item {
    Action(Retained<UIButton>, Action),
    Toggle(Retained<UISwitch>, Action),
    Message(Draft),
    Single(SingleLine),
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MeeseeksControlTarget"]
    #[ivars = Item]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}
    unsafe impl UIScrollViewDelegate for Target {}
    unsafe impl UITextViewDelegate for Target {
        #[unsafe(method(textViewDidChange:))]
        fn edit(&self, _: &UITextView) {
            if let Item::Message(editor) = self.ivars() {
                editor.changed();
            }
        }
    }

    impl Target {
        #[unsafe(method(editField))]
        fn edit_field(&self) {
            if let Item::Single(field) = self.ivars() {
                field.changed();
            }
        }

        #[unsafe(method(activate))]
        fn activate(&self) {
            match self.ivars() {
                Item::Action(_, action) | Item::Toggle(_, action) => activate(*action),
                Item::Message(editor) if editor.text.markedTextRange().is_none() => activate(Chat::submit),
                Item::Message(_) => (),
                Item::Single(field) => field.submit(),
            }
        }
    }
);

fn activate(action: Action) {
    update(move |chat, tx| {
        // A long press may open the modal between native hit-testing and Rune's next frame.
        if chat.picker.take().is_none() {
            action(chat, tx);
        }
    });
}

impl Target {
    fn new(mtm: MainThreadMarker, item: Item) -> Retained<Self> {
        let object = Self::alloc(mtm).set_ivars(item);
        // SAFETY: Target is an NSObject subclass with all Rust ivars initialized.
        unsafe { msg_send![super(object), init] }
    }

    fn connect(&self) {
        // SAFETY: UIKit stores non-owning target and delegate pointers. Control retains
        // this Target and detaches it before releasing the corresponding native views.
        unsafe {
            let press = |button: &UIButton| {
                button.addTarget_action_forControlEvents(
                    Some(self),
                    sel!(activate),
                    UIControlEvents::PrimaryActionTriggered,
                );
            };
            match self.ivars() {
                Item::Action(button, _) => press(button),
                Item::Toggle(toggle, _) => toggle.addTarget_action_forControlEvents(
                    Some(self),
                    sel!(activate),
                    UIControlEvents::ValueChanged,
                ),
                Item::Message(editor) => {
                    editor
                        .text
                        .setDelegate(Some(ProtocolObject::from_ref(self)));
                    press(&editor.send);
                }
                Item::Single(field) => {
                    field.text.addTarget_action_forControlEvents(
                        Some(self),
                        sel!(editField),
                        UIControlEvents::EditingChanged,
                    );
                    field.text.addTarget_action_forControlEvents(
                        Some(self),
                        sel!(activate),
                        UIControlEvents::EditingDidEndOnExit,
                    );
                    if let Some(button) = &field.pair {
                        press(button);
                    }
                }
            }
        }
    }

    fn view(&self) -> &UIView {
        match self.ivars() {
            Item::Action(view, _) => view,
            Item::Toggle(view, _) => view,
            Item::Message(editor) => &editor.panel,
            Item::Single(field) => &field.panel,
        }
    }
}

pub(super) struct Control {
    key: &'static str,
    host: Retained<UIView>,
    target: Retained<Target>,
}

impl Control {
    pub(super) fn new(
        mtm: MainThreadMarker,
        key: &'static str,
        model: &Model,
        action: Option<Action>,
    ) -> Self {
        let host = UIView::new(mtm);
        let item = match model {
            Model::Button { .. } => Item::Action(
                UIButton::buttonWithType(UIButtonType::System, mtm),
                action.expect("button action"),
            ),
            Model::Switch(_) => Item::Toggle(UISwitch::new(mtm), action.expect("switch action")),
            Model::Draft { .. } => Item::Message(Draft::new(mtm)),
            Model::Search(_) => Item::Single(SingleLine::new(mtm, false)),
            Model::Invitation { .. } => Item::Single(SingleLine::new(mtm, true)),
        };
        let target = Target::new(mtm, item);
        target.connect();
        host.addSubview(target.view());
        Self { key, host, target }
    }

    pub(super) fn draft_matches(&self, value: &str) -> bool {
        matches!(self.target.ivars(), Item::Message(editor)
            if editor.edits.can_restore(editor.text.markedTextRange().is_some())
            && editor.text.text().isEqualToString(&NSString::from_str(value)))
    }

    pub(super) fn focus(&self) {
        if let Item::Message(editor) = self.target.ivars() {
            editor.text.becomeFirstResponder();
        }
    }

    fn mounted(&self, window: &UIWindow) -> bool {
        self.host
            .window()
            .as_deref()
            .is_some_and(|current| std::ptr::eq(current, window))
    }

    pub(super) fn attached(&self, window: &UIWindow, model: &Model) -> bool {
        self.mounted(window)
            && match (self.target.ivars(), model) {
                (Item::Toggle(toggle, _), Model::Switch(enabled)) => toggle.isOn() == *enabled,
                (Item::Message(draft), Model::Draft { submit, .. }) => {
                    draft.send.isEnabled() == (*submit && draft.text.markedTextRange().is_none())
                }
                _ => true,
            }
    }

    pub(super) fn place(
        &self,
        mtm: MainThreadMarker,
        window: &UIWindow,
        bounds: CGRect,
        model: &Model,
        clip: Option<[f64; 2]>,
        blocked: bool,
    ) {
        let first = !self.mounted(window);
        let (x, y) = (bounds.origin.x, bounds.origin.y);
        let (w, h) = (bounds.size.width, bounds.size.height);
        let range = clip.unwrap_or([y, y + h]);
        let Some([top, height]) = visible_range(y, h, range) else {
            self.host.setHidden(true);
            return;
        };
        self.host.setFrame(rect(x, top, w, height));
        self.host.setClipsToBounds(height < h);
        self.host.setHidden(false);
        self.host.setUserInteractionEnabled(!blocked);
        self.host.setAccessibilityElementsHidden(blocked, mtm);
        self.target.view().setFrame(rect(0., y - top, w, h));
        if first {
            window.addSubview(&self.host);
        }

        match (self.target.ivars(), model) {
            (
                Item::Action(button, _),
                Model::Button {
                    label: name,
                    symbol,
                    title,
                    enabled,
                },
            ) => {
                let prominent = symbol.is_empty() && title.is_none();
                let config = button_config(mtm, prominent);
                if let Some((subtitle, appearance, focused)) = title {
                    button
                        .setContentHorizontalAlignment(UIControlContentHorizontalAlignment::Center);
                    config.setTitleAlignment(UIButtonConfigurationTitleAlignment::Center);
                    let data = NSData::with_bytes(character::clip(*appearance, *focused));
                    let face = UIImage::imageWithData_scale(&data, 6.);
                    config.setImage(face.as_deref());
                    config.setTitle(Some(&NSString::from_str(name)));
                    if subtitle.is_empty() {
                        label(mtm, button, self.key, name);
                    } else {
                        config.setSubtitle(Some(&NSString::from_str(subtitle)));
                        label(mtm, button, self.key, &format!("{name}, {subtitle}"));
                    }
                    config.setContentInsets(insets(6.));
                    config.setImagePadding(5.);
                } else {
                    label(mtm, button, self.key, name);
                    if prominent {
                        config.setTitle(Some(&NSString::from_str(name)));
                    } else {
                        let icon = UIImage::systemImageNamed(&NSString::from_str(symbol));
                        config.setImage(icon.as_deref());
                        config.setContentInsets(insets(0.));
                    }
                }
                button.setConfiguration(Some(&config));
                button.setEnabled(*enabled);
            }
            (Item::Toggle(toggle, _), Model::Switch(enabled)) => {
                label(mtm, toggle, self.key, "Notifications");
                toggle.sizeToFit();
                toggle.setCenter(CGPoint::new(w * 0.5, y - top + h * 0.5));
                if toggle.isOn() != *enabled {
                    toggle.setOn_animated(*enabled, !first);
                }
            }
            (
                Item::Message(editor),
                Model::Draft {
                    label,
                    value,
                    line,
                    submit,
                },
            ) => {
                editor.apply(mtm, bounds.size, label, value, *line, *submit);
            }
            (Item::Single(field), Model::Search(query)) => {
                field.layout(mtm, bounds.size, self.key, "Search messages", true);
                if first {
                    field.text.setText(Some(&NSString::from_str(query)));
                    field.text.becomeFirstResponder();
                }
            }
            (Item::Single(field), Model::Invitation { editable }) => {
                field.layout(mtm, bounds.size, self.key, "Paste an invitation", *editable);
            }
            _ => unreachable!("one native control type per Rune key"),
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if let Item::Message(editor) = self.target.ivars() {
            // SAFETY: nil clears the delegate before its owning Rust control is dropped.
            unsafe { editor.text.setDelegate(None) };
        }
        self.host.endEditing(true);
        self.host.removeFromSuperview();
    }
}
