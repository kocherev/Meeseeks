//! A pronoun supplies no subject. Resolve only one change to the preceding
//! owner statement, keeping its currency, words and qualifications.
use super::*;
use meeseeks::ledger::HistoryOrigin;
use std::cmp::Ordering;

fn value(text: &str) -> Option<(char, u16)> {
    let currency = text.chars().next()?;
    let digits = text.strip_prefix(currency)?;
    if !matches!(currency, '$' | '£' | '€')
        || digits.len() > 4
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    Some((currency, digits.parse().ok()?))
}

pub(super) struct Change<'a> {
    amount: &'a str,
    order: Option<Ordering>,
}

impl<'a> Change<'a> {
    pub(super) fn parse(message: &'a str) -> Option<Self> {
        if message.len() > 160 {
            return None;
        }
        let (prefix, amount) = sentence(message).rsplit_once(' ')?;
        value(amount)?;
        let prefix = prefix.to_ascii_lowercase().replace('’', "'");
        let order = match prefix.as_str() {
            "actually, we're increasing it to" | "actually, we're raising it to" => {
                Some(Ordering::Greater)
            }
            "actually, we're decreasing it to" | "actually, we're lowering it to" => {
                Some(Ordering::Less)
            }
            "actually, make that" | "actually, it's" | "actually, it is" => None,
            _ => return None,
        };
        Some(Self { amount, order })
    }

    fn replace(&self, original: &str) -> Option<String> {
        let sentence = sentence(original);
        let mut words = sentence.split_whitespace().filter(|word| {
            word.contains(|c: char| c.is_numeric() || matches!(c, '$' | '£' | '€' | '%'))
        });
        let old = words.next()?;
        let (currency, before) = value(old)?;
        let (unit, after) = value(self.amount)?;
        if words.next().is_some()
            || unit != currency
            || before == after
            || self.order.is_some_and(|o| o != after.cmp(&before))
        {
            return None;
        }
        Some(original.replacen(old, self.amount, 1))
    }

    pub(super) async fn resolve(
        &self,
        store: &Store,
        job: &Job,
        input: &Input,
        excerpt: &str,
        proposed: &str,
    ) -> Result<String> {
        ensure!(sentence(excerpt) == sentence(&job.prompt) && job.id > 1);
        let previous = job.id - 1;
        let original = store
            .ledger
            .history_job(job.agent, job.id, previous)
            .await?
            .into_iter()
            .find(|row| row.origin == HistoryOrigin::OwnerPrompt && !row.truncated)
            .context("No preceding owner statement.")?
            .snippet;
        ensure!(
            store.ledger.reminder_origin(previous).await?.0
                == store.ledger.reminder_origin(job.id).await?.0
        );
        let source = store
            .notes
            .correction_source(job.agent, &input.key, input.expected_revision, job.id)
            .await?
            .filter(|row| row.job == Some(previous))
            .context("No matching source for this amount.")?;
        ensure!(
            matches!(source.reason, Reason::Decision | Reason::BusinessRule)
                && source.audience.is_empty()
                && matches!(source.action.as_str(), "save" | "correct")
        );
        let before = source.note.text.context("Missing previous amount.")?;
        ensure!(sentence(&original).eq_ignore_ascii_case(sentence(&before)));
        validate_capture(
            source.reason,
            &original,
            source.excerpt.as_deref().unwrap_or_default(),
            &before,
        )?;
        let revised = self
            .replace(&before)
            .context("Check the amount and currency.")?;
        ensure!(
            [&job.prompt, &revised]
                .iter()
                .any(|s| sentence(s).eq_ignore_ascii_case(sentence(proposed)))
        );
        validate_capture(source.reason, &revised, &revised, &revised)?;
        Ok(revised)
    }
}

fn sentence(text: &str) -> &str {
    text.strip_suffix('.').unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_keep_the_unit_and_require_a_single_consistent_amount() {
        let raise = Change::parse("Actually, we’re raising it to £750.").unwrap();
        assert_eq!(
            raise.replace("We bill £500 per session.").as_deref(),
            Some("We bill £750 per session.")
        );
        for original in [
            "We bill $500 per session.",
            "We bill £900 per session.",
            "We bill £750 per session.",
            "We bill £500 for 4 sessions.",
            "We bill £500 plus £250.",
            "We bill £500 plus 5%.",
            "We bill 500 per session.",
        ] {
            assert_eq!(raise.replace(original), None, "{original}");
        }
        for message in [
            "What if we increase it to £750?",
            "Actually, it's £750 for now.",
            "Actually, it's £750.00.",
            "Actually, it's £750 or £850.",
            "Actually, make that £0750.",
            "Actually, make that £10000.",
            "Actually, it's £750!",
            "Actually, it's £750. Don't save this.",
        ] {
            assert!(Change::parse(message).is_none(), "{message}");
        }
    }
}
