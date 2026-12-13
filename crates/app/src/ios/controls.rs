mod voice;
use super::{
    Edits, RIM, TAP,
    native::{Action, DraftModel, Model, update},
    visible_range,
};
use crate::chat::{Chat, Page};
use objc2::{
    DefinedClass, Encode, MainThreadMarker, MainThreadOnly, available, class, define_class, ffi,
    msg_send,
    rc::Retained,
    runtime::{AnyProtocol, Bool, ProtocolObject},
    sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSInvocation, NSMethodSignature, NSObject, NSObjectProtocol, NSString,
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

fn disc(
    mtm: MainThreadMarker,
    key: &str,
    name: &str,
    symbol: &str,
    palette: Option<&UIImageSymbolConfiguration>,
) -> Retained<UIButton> {
    // A single SF Symbol keeps its cutout when UIKit dims a disabled action.
    let button = UIButton::buttonWithType(UIButtonType::System, mtm);
    label(mtm, &button, key, name);
    let config = UIButtonConfiguration::plainButtonConfiguration(mtm);
    config.setBaseForegroundColor(Some(&UIColor::labelColor()));
    config.setContentInsets(insets(0.));
    // SF Symbols uses a font size. At 25pt the arrow circle draws about 32pt across.
    let size = UIImageSymbolConfiguration::configurationWithPointSize(25.);
    config.setPreferredSymbolConfigurationForImage(Some(&size));
    let icon = UIImage::systemImageNamed_withConfiguration(
        &NSString::from_str(symbol),
        palette.map(|style| &**style),
    );
    config.setImage(icon.as_deref());
    button.setConfiguration(Some(&config));
    button
}

const WIDE_INSET: f64 = 10. - RIM;

#[derive(Clone, Copy, PartialEq)]
struct DraftConstraints {
    inline: f64,
    wide: f64,
    line: f32,
    compact: bool,
}

struct Draft {
    accessibility: Retained<UIView>,
    panel: Retained<UIVisualEffectView>,
    text: Retained<UITextView>,
    hint: Retained<UILabel>,
    file: Retained<UIButton>,
    send: Retained<UIButton>,
    mic: Retained<UIButton>,
    stop: Retained<UIButton>,
    voice: std::cell::Cell<super::dictation::Dictation>,
    edits: Edits,
    measured: std::cell::Cell<f32>,
    constraints: std::cell::Cell<Option<DraftConstraints>>,
}

impl Draft {
    fn new(mtm: MainThreadMarker, origin: u64) -> Self {
        let panel = glass(mtm, TAP / 2. + RIM);
        let text = UITextView::new(mtm);
        let hint = UILabel::new(mtm);
        let file = disc(
            mtm,
            "file",
            crate::view::composer::ATTACH_LABEL,
            "plus.circle.fill",
            Some(
                &UIImageSymbolConfiguration::configurationWithHierarchicalColor(
                    &UIColor::secondaryLabelColor(),
                ),
            ),
        );
        super::attachments::install(mtm, &file, origin);
        let mic = disc(
            mtm,
            "mic",
            "Dictate message",
            "mic.circle.fill",
            Some(
                &UIImageSymbolConfiguration::configurationWithHierarchicalColor(
                    &UIColor::secondaryLabelColor(),
                ),
            ),
        );
        let stop = disc(
            mtm,
            "stop",
            "Stop and edit",
            "stop.circle.fill",
            Some(
                &UIImageSymbolConfiguration::configurationWithHierarchicalColor(
                    &UIColor::systemRedColor(),
                ),
            ),
        );
        let send = disc(
            mtm,
            "send",
            crate::view::composer::SEND_LABEL,
            "arrow.up.circle.fill",
            None,
        );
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
        Self {
            accessibility: UIView::new(mtm),
            panel,
            text,
            hint,
            file,
            send,
            mic,
            stop,
            voice: Default::default(),
            edits: Edits::default(),
            measured: std::cell::Cell::new(0.),
            constraints: std::cell::Cell::new(None),
        }
    }

    // Hidden siblings of the Rune canvas can still appear in the accessibility tree.
    fn show(&self, button: &UIButton, visible: bool) {
        match (button.superview().is_some(), visible) {
            (false, true) => self.panel.contentView().addSubview(button),
            (true, false) => button.removeFromSuperview(),
            _ => (),
        }
    }

    fn measure(&self) {
        let Some(DraftConstraints {
            inline,
            wide,
            line,
            compact,
        }) = self.constraints.get()
        else {
            return;
        };
        if inline <= 0. {
            return;
        }
        let line = f64::from(line).ceil();
        let first = TAP.max(line + 8.);
        let padding = self.text.textContainerInset();
        // Normalize UIKit's fit to inline padding so a change of insets can't
        // trigger another resize. Probe the other width only at the boundary.
        let fit = |width| {
            let h = self.text.sizeThatFits(CGSize::new(width, 500.)).height;
            (h - padding.top - padding.bottom + first - line).ceil()
        };
        let height = if compact {
            fit(inline)
        } else if f64::from(self.measured.get()) > first + 1. {
            let full = fit(wide);
            if full > first + 1. { full } else { fit(inline) }
        } else {
            let short = fit(inline);
            if short > first + 1. {
                fit(wide).max(first + line)
            } else {
                short
            }
        } as f32;
        if self.measured.replace(height) != height {
            update(move |chat, tx| {
                chat.editor_height = height;
                tx.follow_edge();
            });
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

    fn layout(&self, size: CGSize, file: bool, line: f32, expanded: bool) {
        let (w, h) = (size.width - 2. * RIM, size.height - 2. * RIM);
        let (leading, trailing, toolbar) = if expanded {
            (WIDE_INSET, WIDE_INSET, TAP)
        } else {
            (if file { TAP } else { 0. }, TAP, 0.)
        };
        self.file.setFrame(rect(RIM, RIM + h - TAP, TAP, TAP));
        self.send
            .setFrame(rect(RIM + w - TAP, RIM + h - TAP, TAP, TAP));
        self.mic.setFrame(self.send.frame());
        self.stop.setFrame(self.file.frame());
        let width = (w - leading - trailing).max(1.);
        self.text
            .setFrame(rect(RIM + leading, RIM, width, (h - toolbar).max(1.)));
        let line = f64::from(line).ceil();
        let inset = if file { 0. } else { 11. };
        let padding = ((TAP - line) * 0.5).max(4.);
        self.text.setTextContainerInset(UIEdgeInsets {
            top: if expanded { 8. } else { padding },
            bottom: if expanded { 2. } else { padding },
            left: inset,
            right: 0.,
        });
        self.hint.setFrame(rect(
            RIM + leading + inset + 5.,
            RIM + padding,
            (width - inset - 10.).max(0.),
            line,
        ));
    }

    fn apply(&self, mtm: MainThreadMarker, model: &DraftModel) {
        let width = self.panel.bounds().size.width - 2. * RIM;
        let constraints = DraftConstraints {
            inline: width - TAP - if model.attach.is_some() { TAP } else { 0. },
            wide: width - 2. * WIDE_INSET,
            line: model.line,
            compact: model.compact,
        };
        let mut needs_measure = self.constraints.replace(Some(constraints)) != Some(constraints);
        if self.voice.get().id().is_some() {
            if model.dictate && model.attach == Some(true) {
                if needs_measure {
                    self.measure();
                }
                return;
            }
            self.cancel_voice();
        }
        self.show(&self.mic, model.dictate);
        self.show(&self.send, !model.dictate);
        self.show(&self.file, model.attach.is_some());
        self.file.setEnabled(model.attach.unwrap_or(false));
        label(mtm, &self.text, "message", &model.label);
        self.hint.setText(Some(&NSString::from_str(&model.label)));
        let composing = self.text.markedTextRange().is_some();
        if self.edits.can_restore(composing) {
            let value = NSString::from_str(&model.value);
            if !self.text.text().isEqualToString(&value) {
                self.text.setText(Some(&value));
                needs_measure = true;
            }
        }
        self.hint.setHidden(!self.text.text().is_empty());
        self.send.setEnabled(model.submit && !composing);
        if needs_measure {
            self.measure();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Search,
    Invitation,
    AgentName,
}

struct SingleLine {
    field: Field,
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
fn configure_field(text: &UITextField, field: Field) -> bool {
    let secure = field == Field::Invitation;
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
        text.setReturnKeyType(match field {
            Field::Invitation => UIReturnKeyType::Go,
            Field::AgentName => UIReturnKeyType::Done,
            Field::Search => UIReturnKeyType::Search,
        });
    }
    true
}

impl SingleLine {
    fn new(mtm: MainThreadMarker, field: Field) -> Self {
        let panel = glass(mtm, 25.);
        let text = UITextField::new(mtm);
        text.setFont(Some(&body_font()));
        text.setAdjustsFontForContentSizeCategory(true);
        let ready = configure_field(&text, field);
        text.setEnabled(ready);
        text.setClearButtonMode(UITextFieldViewMode::WhileEditing);
        let content = panel.contentView();
        content.addSubview(&text);
        let pair = (field == Field::Invitation).then(|| {
            disc(
                mtm,
                "pair",
                "Pair this device",
                "arrow.right.circle.fill",
                None,
            )
        });
        if let Some(button) = &pair {
            content.addSubview(button);
        }
        Self {
            panel,
            text,
            pair,
            field,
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
            let field = self.field;
            update(move |chat, tx| {
                if field == Field::AgentName && chat.board.naming {
                    chat.board.name = TextEdit::new(query);
                } else if field == Field::Search
                    && chat.page == Page::Search
                    && chat.query.text != query
                {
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
            let field = self.field;
            update(move |chat, tx| {
                if field == Field::AgentName {
                    chat.create_bot(tx);
                } else if chat.page == Page::Search {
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

        #[unsafe(method(prepareMenu))]
        fn prepare_menu(&self) {
            // UIKit reloads the active keyboard during menu presentation.
            // Leave a focused draft alone, but avoid waking Rune's keyboard.
            if let Some((_, canvas)) = super::native::host(self.mtm())
                && canvas.isFirstResponder()
            {
                canvas.resignFirstResponder();
            }
        }

        #[unsafe(method(recordVoice))]
        fn record_voice(&self) {
            if let Item::Message(editor) = self.ivars() { editor.record(); }
        }

        #[unsafe(method(endVoice))]
        fn end_voice(&self) {
            if let Item::Message(editor) = self.ivars() { editor.finish(false); }
        }

        #[unsafe(method(activate))]
        fn activate(&self) {
            match self.ivars() {
                Item::Action(_, action) | Item::Toggle(_, action) => activate(*action),
                Item::Message(editor) if editor.voice.get().id().is_some() => editor.finish(true),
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
                    editor.file.addTarget_action_forControlEvents(
                        Some(self),
                        sel!(prepareMenu),
                        UIControlEvents::MenuActionTriggered,
                    );
                    editor.mic.addTarget_action_forControlEvents(
                        Some(self),
                        sel!(recordVoice),
                        UIControlEvents::PrimaryActionTriggered,
                    );
                    editor.stop.addTarget_action_forControlEvents(
                        Some(self),
                        sel!(endVoice),
                        UIControlEvents::PrimaryActionTriggered,
                    );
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

// Rune reports the final keyboard inset. UIKit owns the intervening frames.
struct DraftDock {
    left: Retained<NSLayoutConstraint>,
    width: Retained<NSLayoutConstraint>,
    height: Retained<NSLayoutConstraint>,
    bottom: Retained<NSLayoutConstraint>,
}

impl DraftDock {
    fn mount(root: &UIView, host: &UIView, mtm: MainThreadMarker) -> Self {
        root.addSubview(host);
        host.setTranslatesAutoresizingMaskIntoConstraints(false);
        let dock = Self {
            left: host
                .leftAnchor()
                .constraintEqualToAnchor(&root.leftAnchor()),
            width: host.widthAnchor().constraintEqualToConstant(0.),
            height: host.heightAnchor().constraintEqualToConstant(0.),
            bottom: host
                .bottomAnchor()
                .constraintEqualToAnchor(&root.keyboardLayoutGuide().topAnchor()),
        };
        NSLayoutConstraint::activateConstraints(
            &NSArray::from_slice(&[&*dock.left, &*dock.width, &*dock.height, &*dock.bottom]),
            mtm,
        );
        dock
    }

    fn update(&self, bounds: CGRect, gap: f32) {
        for (constraint, value) in [
            (&self.left, bounds.origin.x),
            (&self.width, bounds.size.width),
            (&self.height, bounds.size.height),
            (&self.bottom, -f64::from(gap)),
        ] {
            if constraint.constant() != value {
                constraint.setConstant(value);
            }
        }
    }
}

pub(super) struct Control {
    key: &'static str,
    host: Retained<UIView>,
    target: Retained<Target>,
    dock: Option<DraftDock>,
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
            Model::Profile(_) | Model::Button { .. } => Item::Action(
                UIButton::buttonWithType(UIButtonType::System, mtm),
                action.expect("button action"),
            ),
            Model::Switch(_) => Item::Toggle(UISwitch::new(mtm), action.expect("switch action")),
            Model::Draft(model) => Item::Message(Draft::new(mtm, model.origin)),
            Model::AgentName => Item::Single(SingleLine::new(mtm, Field::AgentName)),
            Model::Search(_) => Item::Single(SingleLine::new(mtm, Field::Search)),
            Model::Invitation { .. } => Item::Single(SingleLine::new(mtm, Field::Invitation)),
        };
        let target = Target::new(mtm, item);
        target.connect();
        host.addSubview(target.view());
        Self {
            key,
            host,
            target,
            dock: None,
        }
    }

    pub(super) fn keyboard_overlap(&self) -> Option<f32> {
        let dock = self.dock.as_ref()?;
        let root = self.host.superview()?;
        // SAFETY: read the mounted composer's presentation layer on the main thread.
        let frame = unsafe { self.host.layer().presentationLayer()? }.frame();
        let rest =
            root.bounds().size.height - root.safeAreaInsets().bottom + dock.bottom.constant();
        Some((rest - frame.origin.y - frame.size.height).max(0.) as f32)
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
                (Item::Message(draft), Model::Draft(model)) => {
                    draft.voice.get().id().is_some()
                        || draft.send.isEnabled()
                            == (model.submit && draft.text.markedTextRange().is_none())
                }
                _ => true,
            }
    }

    pub(super) fn place(
        &mut self,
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
        let frame = rect(x, top, w, height);
        let content = rect(0., y - top, w, h);
        if let (Item::Message(editor), Model::Draft(draft)) = (self.target.ivars(), model) {
            let Some(root) = window.rootViewController().and_then(|vc| vc.viewIfLoaded()) else {
                return;
            };
            // UIKit presents menus through the canvas controller. Rune publishes
            // its own accessibility list, so expose the draft beside the canvas.
            if first {
                self.dock = Some(DraftDock::mount(&root, &self.host, mtm));
                editor.accessibility.setUserInteractionEnabled(false);
                let elements = NSArray::from_slice(&[&*self.host as &objc2::runtime::AnyObject]);
                // SAFETY: the only element is a live accessibility container.
                unsafe {
                    editor
                        .accessibility
                        .setAccessibilityElements(Some(&elements), mtm)
                };
                window.addSubview(&editor.accessibility);
            }
            editor.accessibility.setFrame(frame);
            let previous = self.host.frame();
            self.dock
                .as_ref()
                .expect("mounted composer")
                .update(frame, draft.bottom_gap);
            let file = draft.attach.is_some();
            let line = draft.line;
            let expanded = draft.expanded;
            let layout = move |target: &Target| {
                if first || previous.size != frame.size {
                    root.layoutIfNeeded();
                }
                target.view().setFrame(content);
                if let Item::Message(editor) = target.ivars() {
                    editor.layout(bounds.size, file, line, expanded);
                }
            };
            // Only animate line growth. A keyboard change never starts a second curve.
            if !first
                && draft.duration > 0.
                && previous.size.width == w
                && previous.size.height != height
            {
                let target = self.target.clone();
                UIView::animateWithDuration_delay_options_animations_completion(
                    draft.duration,
                    0.,
                    UIViewAnimationOptions::BeginFromCurrentState
                        | UIViewAnimationOptions::AllowUserInteraction
                        | UIViewAnimationOptions::CurveEaseOut,
                    &block2::StackBlock::new(move || layout(&target)),
                    None,
                    mtm,
                );
            } else {
                layout(&self.target);
            }
        } else {
            if first {
                window.addSubview(&self.host);
            }
            self.host.setFrame(frame);
            self.target.view().setFrame(content);
        }
        self.host.setClipsToBounds(height < h);
        self.host.setHidden(false);
        self.host.setUserInteractionEnabled(!blocked);
        self.host.setAccessibilityElementsHidden(blocked, mtm);
        match (self.target.ivars(), model) {
            (
                Item::Action(button, _),
                Model::Button {
                    label: name,
                    symbol,
                    enabled,
                },
            ) => {
                let prominent = symbol.is_empty();
                let config = button_config(mtm, prominent);
                label(mtm, button, self.key, name);
                if prominent {
                    config.setTitle(Some(&NSString::from_str(name)));
                } else {
                    let icon = UIImage::systemImageNamed(&NSString::from_str(symbol));
                    config.setImage(icon.as_deref());
                    config.setContentInsets(insets(0.));
                }
                button.setConfiguration(Some(&config));
                button.setEnabled(*enabled);
            }
            (Item::Action(button, _), Model::Profile(name)) => {
                label(mtm, button, self.key, name);
                let config = UIButtonConfiguration::plainButtonConfiguration(mtm);
                config.setBaseForegroundColor(Some(&UIColor::labelColor()));
                config.setCornerStyle(UIButtonConfigurationCornerStyle::Large);
                button.setConfiguration(Some(&config));
            }
            (Item::Toggle(toggle, _), Model::Switch(enabled)) => {
                label(mtm, toggle, self.key, "Notifications");
                toggle.sizeToFit();
                toggle.setCenter(CGPoint::new(w * 0.5, y - top + h * 0.5));
                if toggle.isOn() != *enabled {
                    toggle.setOn_animated(*enabled, !first);
                }
            }
            (Item::Message(editor), Model::Draft(model)) => editor.apply(mtm, model),
            (Item::Single(field), Model::AgentName) => {
                field.layout(mtm, bounds.size, self.key, "Agent name", true);
                if first {
                    field.text.becomeFirstResponder();
                }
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
            editor.accessibility.removeFromSuperview();
            editor.cancel_voice();
            // SAFETY: nil clears the delegate before its owning Rust control is dropped.
            unsafe { editor.text.setDelegate(None) };
        }
        self.host.endEditing(true);
        self.host.removeFromSuperview();
    }
}
