//! A chat correction must identify the same product, account and terms
//! before replacing a price.
use super::words;
use anyhow::{Context, Result, ensure};
use std::cmp::Ordering;

pub(super) const CURRENCIES: [char; 3] = ['$', '£', '€'];

struct Price {
    subject: String,
    qualifier: Option<String>,
    currency: char,
    amount: u16,
    direction: Option<Ordering>,
    declared: bool,
}

pub(super) fn declared(fact: &str) -> Result<bool> {
    Ok(parse(fact)?.is_some_and(|price| price.declared))
}

pub(super) fn check_change(old: &str, new: &str) -> Result<()> {
    let old = parse(old)?.context("Check the original price and subject.")?;
    let new = parse(new)?.context("State the new price and subject.")?;
    ensure!(
        old.subject == new.subject
            && old.qualifier == new.qualifier
            && old.currency == new.currency
            && new
                .direction
                .is_none_or(|d| d == new.amount.cmp(&old.amount)),
        "Check the subject, currency and direction of this change."
    );
    Ok(())
}

fn parse(text: &str) -> Result<Option<Price>> {
    let Some(start) = text.find(CURRENCIES) else {
        return Ok(None);
    };
    let (prefix, value) = text.split_at(start);
    let currency = value.chars().next().unwrap();
    let value = value[currency.len_utf8()..].trim_end_matches(['.', '!']);
    let (amount, suffix) = value.split_once(' ').unwrap_or((value, ""));
    ensure!(
        !amount.is_empty()
            && amount.len() <= 4
            && (amount.len() == 1 || !amount.starts_with('0'))
            && amount.bytes().all(|b| b.is_ascii_digit())
            && !suffix.contains(CURRENCIES),
        "Use a single unambiguous amount."
    );
    let prefix = prefix.trim_end().to_lowercase().replace('’', "'");
    let prefix = prefix.strip_prefix("actually, ").unwrap_or(&prefix);
    let mut direction = None;
    let mut qualifier = None;
    let (subject, declared) = if let Some(lead) = [
        " charge",
        " charging",
        " bill",
        " invoice",
        " quote",
        " decided on",
    ]
    .into_iter()
    .find_map(|verb| prefix.strip_suffix(verb))
    {
        // A lead such as “For Acme we” limits the price to one customer.
        if !matches!(
            lead,
            "we" | "we now"
                | "we always"
                | "we're"
                | "we are"
                | "i"
                | "i now"
                | "i always"
                | "i'm"
                | "i am"
        ) && super::admission::completed_decision(lead) != Some("to")
        {
            qualifier = Some(lead.to_owned());
        }
        (
            suffix.to_owned(),
            matches!(prefix, "we charge" | "we're charging" | "we are charging"),
        )
    } else if let Some(item) = prefix
        .strip_suffix(" is now")
        .or_else(|| prefix.strip_suffix(" is"))
    {
        let named = matches!(
            item.split_whitespace().last(),
            Some("fee" | "price" | "rate" | "charge" | "cost")
        );
        (
            format!("{item} {suffix}"),
            named && (item.starts_with("our ") || item.starts_with("the ")),
        )
    } else if let Some(change) = prefix.strip_suffix(" to") {
        let Some((verb, item)) = ["we're ", "we are ", "we've ", "we have ", "we "]
            .iter()
            .find_map(|lead| change.strip_prefix(lead))
            .and_then(|s| s.split_once(' '))
        else {
            return Ok(None);
        };
        direction = match verb {
            "increasing" | "increased" | "raising" | "raised" => Some(Ordering::Greater),
            "reducing" | "reduced" | "lowering" | "lowered" | "decreasing" | "decreased" => {
                Some(Ordering::Less)
            }
            "changing" | "changed" | "setting" | "set" => None,
            _ => return Ok(None),
        };
        (format!("{item} {suffix}"), true)
    } else {
        return Ok(None);
    };
    let normalized = words(&subject);
    // "Client A" and "Plan A" use the article as part of the name.
    let subject = normalized.trim();
    let subject = subject.strip_prefix("for ").unwrap_or(subject);
    let subject = ["a ", "an ", "the ", "our ", "my "]
        .iter()
        .find_map(|article| subject.strip_prefix(article))
        .unwrap_or(subject);
    let subject = [" fee", " price", " rate", " cost", " charge", " amount"]
        .iter()
        .find_map(|noun| subject.strip_suffix(noun))
        .unwrap_or(subject);
    let generic = "a an the our my fee price rate charge cost amount current new old default \
                   standard for client customer per month monthly year annually each";
    ensure!(
        subject
            .split_whitespace()
            .any(|word| word.chars().any(char::is_alphabetic)
                && !generic.split_whitespace().any(|w| w == word)),
        "Name the product or service."
    );
    Ok(Some(Price {
        subject: subject.into(),
        qualifier,
        currency,
        amount: amount.parse()?,
        direction,
        declared,
    }))
}
