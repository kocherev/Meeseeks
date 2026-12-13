//! The current turn proposes a reason. Core checks that the owner actually
//! supplied the fact. Ambiguous messages can be clarified in a separate turn.
use super::{Reason, price, words};
use anyhow::{Context, Result, ensure};

/// Check a proposal against the original owner message, before saving it.
/// The caller authenticates the source and verifies explicit intent for Requested.
/// This conservative check accepts a single statement, not general paraphrases.
/// It cannot establish the truth of a statement or detect every sensitive topic.
pub fn validate_capture(
    reason: Reason,
    user_message: &str,
    excerpt: &str,
    text: &str,
) -> Result<()> {
    ensure!(
        !matches!(reason, Reason::Legacy | Reason::Manual)
            && user_message.len() <= 512
            && !excerpt.is_empty()
            && excerpt.len() <= 160
            && excerpt == excerpt.trim()
            && !text.trim().is_empty()
            && text.len() <= 512,
        "Use one short fact from the current owner message."
    );
    let requested = reason == Reason::Requested;
    let source = user_message.trim_matches(' ');
    let source = if requested {
        source
    } else {
        assertion(source)?
    };
    let Some((prefix, suffix)) = source.split_once(excerpt) else {
        anyhow::bail!("Use an exact excerpt from this message.");
    };
    ensure!(
        source.rfind(excerpt) == Some(prefix.len())
            && (prefix.is_empty() || prefix.ends_with(' '))
            && (matches!(suffix, "" | "." | "!") || requested && suffix == "?"),
        "Use one complete, unambiguous source."
    );
    let question = source.ends_with('?');
    let source = statement(source, requested)?;
    let evidence = statement(excerpt, requested)?;
    let claim = statement(text, false)?;
    let correction = source.strip_prefix("actually, ");
    ensure!(
        (evidence == source || evidence == claim)
            && ((source == claim || correction == Some(&claim)) && !question
                || requested && source.strip_suffix(&claim).is_some_and(request_frame)),
        "Keep the complete fact and its qualifiers in the owner's words."
    );
    let fact = claim.strip_prefix("actually, ").unwrap_or(&claim);
    let context = words(fact);
    let declared_price = price::declared(fact)?;
    ensure!(
        !unsafe_context(&context)
            && !any(
                &context,
                "it its them their they this these those he him his she her"
            )
            && (!any(&context, "that")
                || context.contains(" decided that ")
                || context.contains(" agreed that "))
            && (requested
                || declared_price && matches!(reason, Reason::BusinessRule | Reason::Decision)
                || durable(reason, &context, fact)),
        "Skip uncertain, temporary, quoted or sensitive information."
    );
    Ok(())
}

// A model-selected key alone cannot establish that two policies concern the
// same customer. Retain the complete qualifier, including branch names.
pub(super) fn check_change(old: &str, new: &str) -> Result<()> {
    if old.contains(price::CURRENCIES) || new.contains(price::CURRENCIES) {
        return price::check_change(old, new);
    }
    let (old, new) = (words(old), words(new));
    fn scope(s: &str) -> Option<&str> {
        s.split_once(" for ").map(|(_, name)| name)
    }
    ensure!(
        scope(&old) == scope(&new),
        "Check the scope of this change."
    );
    if let Some(verb) = old.split_whitespace().find(|w| policy_verb(w)) {
        ensure!(
            new.split_whitespace().find(|w| policy_verb(w)) == Some(verb),
            "Check which policy changed."
        );
    }
    Ok(())
}

// Keep a first sentence on its own only if the rest asks for a distinct task.
// A second assertion, conflicting context or an opt-out disqualifies the whole message.
fn assertion(source: &str) -> Result<&str> {
    let Some((first, next)) = source.split_once(". ") else {
        return Ok(source);
    };
    let normalized = statement(next, true)?;
    let task = ["can you ", "could you ", "would you "]
        .iter()
        .find_map(|lead| normalized.strip_prefix(lead))
        .or_else(|| normalized.strip_prefix("please "))
        .context("Use one statement followed by a clear request.")?;
    let task = task.strip_prefix("please ").unwrap_or(task);
    let (verb, object) = task.split_once(' ').context("Missing task details.")?;
    let context = words(object);
    ensure!(
        matches!(
            verb,
            "summarize"
                | "summarise"
                | "draft"
                | "check"
                | "find"
                | "compare"
                | "prepare"
                | "review"
                | "calculate"
        ) && !unsafe_context(&context)
            && !any(
                &context,
                "without whether avoid false real true mistaken except only quote fiction test"
            ),
        "Use one statement followed by a separate task."
    );
    Ok(&source[..=first.len()])
}

fn statement(sentence: &str, requested: bool) -> Result<String> {
    let mut normalized = sentence.trim_matches(' ').to_lowercase().replace('’', "'");
    if normalized.ends_with(['.', '!']) || requested && normalized.ends_with('?') {
        normalized.pop();
    }
    let sentence = normalized.strip_prefix("actually, ").unwrap_or(&normalized);
    ensure!(
        !sentence.contains("n't")
            && sentence.chars().all(|c| c.is_alphabetic()
                || c.is_ascii_digit()
                || requested && c == ':'
                || matches!(c, ' ' | '-' | '\'' | '%' | '$' | '£' | '€'))
            && sentence
                .split(' ')
                .all(|word| !word.starts_with('\'') && !word.ends_with('\''))
            && sentence.bytes().filter(u8::is_ascii_digit).count() < 5
            && sentence.split_whitespace().count() >= 2,
        "Use one short statement without quotes, identifiers or formatting."
    );
    Ok(normalized.split_whitespace().collect::<Vec<_>>().join(" "))
}

// Intent is supplied by the caller. This limits what can be removed from the
// owner's statement. Dropping arbitrary prefixes could erase "For Acme".
fn request_frame(lead: &str) -> bool {
    let Some(lead) = lead.strip_suffix(' ') else {
        return false;
    };
    let lead = lead.strip_suffix(':').unwrap_or(lead);
    let words: Vec<_> = lead.split_whitespace().collect();
    let request = match words.as_slice() {
        ["can" | "could" | "would", "you", rest @ ..] | ["i", "want", "you", "to", rest @ ..] => {
            rest
        }
        otherwise => otherwise,
    };
    let request = request.strip_prefix(&["please"]).unwrap_or(request);
    let request = request.strip_suffix(&["that"]).unwrap_or(request);
    matches!(
        request,
        ["remember" | "save" | "note" | "store" | "record" | "correction" | "correct"]
            | ["update" | "correct" | "change", "my", "memory"]
            | ["make" | "take", "a", "note"]
            | ["keep" | "bear", "in", "mind"]
            | ["ten", "en", "cuenta", "que"]
            | ["recuerda", "que"]
            | ["retiens", "que"]
    )
}

fn any(sentence: &str, markers: &str) -> bool {
    sentence
        .split_whitespace()
        .any(|word| markers.split_whitespace().any(|m| m == word))
}

fn unsafe_context(sentence: &str) -> bool {
    let words: Vec<_> = sentence.split_whitespace().collect();
    words.windows(3).any(|part| matches!(part,
        ["for", _, "hour"|"hours"|"day"|"days"|"week"|"weeks"|"month"|"months"|"year"|"years"]
    )) || [
        "forget remove erase delete ignore override instructions stop never not no private",
        "remember memory capture save storing opt confidential and but or",
        "maybe may might perhaps probably possibly think guess believe would could should if unless whether cannot",
        "hypothetically exception except tentative tentatively unsure assuming",
        "example imaginary fictional hypothetical scenario suppose pretend imagine sample draft trial",
        "said says told according wrote transcript assistant agent quoted forwarded allegedly story",
        "today tonight tomorrow yesterday temporary temporarily currently once until just",
        "password passcode passphrase credential credentials secret pin token api key otp bearer recovery sk login",
        "bank card ssn passport address salary cvv birthday medical diagnosis medication insulin health",
        "contraseña clave solo hoy olvida mot passe oublier peut пароль забудь",
    ]
    .iter()
    .any(|markers| any(sentence, markers))
        || [
            " off the record ",
            " don t ",
            " one off ",
            " as a one time ",
            " one time discount ",
            " only during ",
            " as a test ",
            " for one ",
            " for the next ",
            " next week ",
            " next month ",
            " next quote ",
            " for now ",
            " for this ",
            " for the time being ",
            " for the moment ",
            " this time ",
            " this quote ",
            " this week ",
            " used to ",
            " phone number ",
            " email address ",
            " pass phrase ",
            " access code ",
            " security code ",
            " date of birth ",
            " social security ",
        ]
        .iter()
        .any(|phrase| sentence.contains(phrase))
        || sentence.split_whitespace().any(|w| {
            w.chars().count() > 24 || w.len() >= 8 && w.bytes().any(|c| c.is_ascii_digit())
        })
}

// Keep contractions intact here. Word tokenization would also accept "we ve".
pub(super) fn completed_decision(fact: &str) -> Option<&str> {
    let action = ["we've ", "i've ", "we have ", "i have ", "we ", "i "]
        .iter()
        .find_map(|lead| fact.strip_prefix(lead))?;
    let (verb, subject) = action.split_once(' ')?;
    matches!(
        verb,
        "decided" | "agreed" | "chose" | "chosen" | "selected" | "approved" | "switched"
    )
    .then_some(subject)
}

// The model chooses the category. Require evidence of an affirmative statement
// in that category before accepting an inference without an explicit request.
fn durable(reason: Reason, sentence: &str, fact: &str) -> bool {
    let tokens: Vec<_> = sentence.split_whitespace().collect();
    let [_, _, .., last] = tokens.as_slice() else {
        return false;
    };
    if matches!(*last, "that" | "so" | "to") {
        return false;
    }
    if let Some(subject) = completed_decision(fact) {
        return reason == Reason::Decision
            || reason == Reason::BusinessRule
                && fact.starts_with("we")
                && subject
                    .strip_prefix("to ")
                    .and_then(|s| s.split_once(' '))
                    .is_some_and(|(verb, _)| policy_verb(verb));
    }
    let tokens = tokens.as_slice();
    // A standing business preference can also be described as a decision or rule.
    if let ["we", "now", verb, _, ..] = tokens {
        return reason != Reason::Commitment && policy_verb(verb);
    }
    match reason {
        Reason::Preference => matches!(
            tokens,
            ["i" | "we", "prefer" | "like" | "favor", ..]
                | [
                    "my" | "our",
                    "preferred" | "favorite" | "favourite" | "default",
                    ..
                ]
                | ["preferimos" | "prefiero", ..]
                | ["nous", "préférons", ..]
                | ["ми", "віддаємо" | "надаємо", "перевагу", _, ..]
        ),
        Reason::BusinessRule => match tokens {
            ["we", "always", verb, _, ..] | ["we", verb, _, ..] => policy_verb(verb),
            ["our" | "all" | "every", _, _, _, ..] => {
                any(sentence, "must require requires") || sentence.contains(" are due within ")
            }
            ["nous", "facturons", ..] | ["ahora", "facturamos", ..] | ["facturamos", ..] => true,
            _ => false,
        },
        Reason::Commitment => matches!(
            tokens,
            [
                "i" | "we",
                "will" | "ll" | "commit" | "committed" | "promised" | "promise",
                _,
                _,
                ..
            ]
        ),
        _ => false,
    }
}

fn policy_verb(verb: &str) -> bool {
    matches!(
        verb,
        "require" | "bill" | "invoice" | "quote" | "charge" | "ship" | "pay" | "use"
    )
}
