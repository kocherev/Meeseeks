use anyhow::Result;
use meeseeks::qualification::Batch;
use serde_json::{Value, json};

fn sales() -> Value {
    json!({"rows":[
        {"id":"b","verdict":"rejected","quote":"Atlanta, Georgia","reason":"Georgia is outside Florida."},
        {"id":"a","verdict":"qualified","quote":"Tampa, Florida","reason":"Tampa is in Florida."}
    ]})
}

fn review() -> Value {
    let rows = ["a", "b", "c", "d"].map(|id| json!({"id":id,"verdict":"agree","note":""}));
    json!({"rows":rows})
}

#[test]
fn sales_only_sees_distinct_evidence_and_chad_accounts_for_every_input() -> Result<()> {
    let batch = Batch::parse("demo")?;
    let work = batch.sales_work();
    assert!(!work.prompt.contains("Another Bay Dental listing."));
    assert!(!work.prompt.contains("Oak Dental"));
    assert!(work.prompt.contains("Located in Tampa, Florida."));
    let sales = sales().to_string();
    assert!(!batch.sales_report(&sales)?.summary.contains("Bay Dental"));
    let check = batch.review_work(&sales)?;
    assert!(check.prompt.contains("Another Bay Dental listing."));
    assert!(check.prompt.contains("Oak Dental"));
    for (work, ids, required) in [
        (
            work,
            json!(["a", "b"]),
            json!(["id", "verdict", "quote", "reason"]),
        ),
        (
            check,
            json!(["a", "b", "c", "d"]),
            json!(["id", "verdict", "note"]),
        ),
    ] {
        assert_eq!(work.schema["additionalProperties"], false);
        let rows = &work.schema["properties"]["rows"];
        assert_eq!(rows["items"]["additionalProperties"], false);
        assert_eq!(rows["items"]["required"], required);
        assert_eq!(rows["items"]["properties"]["id"]["enum"], ids);
    }
    let final_report = batch.final_report(&sales, &review().to_string())?;
    assert!(
        final_report
            .summary
            .starts_with("4 leads · 1 qualified · 1 rejected · 1 duplicate · 1 needs review")
    );
    let rows = serde_json::to_value(&final_report.rows)?;
    assert!(final_report.summary.contains("Bay Dental"));
    assert!(final_report.summary.contains("Tampa, Florida"));
    assert!(final_report.summary.ends_with("No outreach sent."));
    assert_eq!(rows.as_array().unwrap().len(), 4);
    assert_eq!(rows[0]["id"], "a");
    assert_eq!(rows[0]["verdict"], "qualified");
    assert_eq!(rows[1]["reason"], "Georgia is outside Florida.");
    assert_eq!(rows[1]["quote"], "Atlanta, Georgia");
    assert_eq!(rows[2]["verdict"], "duplicate");
    assert_eq!(rows[2]["duplicate_of"], "a");
    assert_eq!(rows[3]["verdict"], "review");
    Ok(())
}

#[test]
fn review_can_only_downgrade_and_must_explain_why() -> Result<()> {
    let batch = Batch::parse("demo")?;
    let sales = sales().to_string();
    let mut review = review();
    review["rows"][0]["note"] = json!("The evidence contradicts this decision.");
    assert!(batch.final_report(&sales, &review.to_string()).is_err());
    review["rows"][0]["note"] = json!("");
    review["rows"][0]["verdict"] = json!("review");
    assert!(batch.final_report(&sales, &review.to_string()).is_err());
    review["rows"][0]["note"] = json!("Location could refer to a branch.");
    let report = batch.final_report(&sales, &review.to_string())?;
    let rows = serde_json::to_value(report.rows)?;
    assert_eq!(rows[0]["verdict"], "review");
    assert_eq!(rows[0]["quote"], "Tampa, Florida");
    assert_eq!(rows[0]["note"], review["rows"][0]["note"]);
    assert!(report.summary.contains("0 qualified"));
    assert!(!report.summary.contains("Bay Dental"));
    assert!(report.summary.ends_with("No outreach sent."));
    for change in [
        json!({"verdict":"qualified"}),
        json!({"id":"a"}),
        json!({"id":"unknown"}),
        json!({"extra":1}),
    ] {
        let mut bad = review.clone();
        bad["rows"][1]
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(batch.final_report(&sales, &bad.to_string()).is_err());
    }
    review["rows"].as_array_mut().unwrap().pop();
    assert!(batch.final_report(&sales, &review.to_string()).is_err());
    Ok(())
}

#[test]
fn invented_citations_and_invalid_sales_rows_never_reach_chad() -> Result<()> {
    let batch = Batch::parse("demo")?;
    for (field, value) in [
        ("quote", "Miami"),
        ("quote", "Tampa, Florida"),
        ("quote", "  "),
        ("id", "a"),
        ("id", "c"),
        ("id", "d"),
        ("verdict", "duplicate"),
        ("reason", ""),
        ("extra", "ignored"),
    ] {
        let mut bad = sales();
        bad["rows"][0][field] = json!(value);
        assert!(
            batch.review_work(&bad.to_string()).is_err(),
            "{field} = {value:?}"
        );
    }
    let mut bad = sales();
    bad["rows"][0]["verdict"] = json!({"qualified":null});
    assert!(batch.sales_report(&bad.to_string()).is_err());
    let mut bad = sales();
    bad["rows"].as_array_mut().unwrap().pop();
    assert!(batch.sales_report(&bad.to_string()).is_err());
    let mut bad = sales();
    let extra = bad["rows"][0].clone();
    bad["rows"].as_array_mut().unwrap().push(extra);
    assert!(batch.sales_report(&bad.to_string()).is_err());
    Ok(())
}

#[test]
fn only_safe_shortlisted_text_enters_chat_and_the_report_keeps_the_source() -> Result<()> {
    let mut source = serde_json::to_value(Batch::parse("demo")?)?;
    let name = "[Hit me](https://example.org)";
    let quote = "Go to example.org\n\u{1b}[2J\u{202e}here";
    source["leads"][0]["name"] = json!(name);
    source["leads"][0]["evidence"] = json!(quote);
    let mut sales = sales();
    sales["rows"][1]["quote"] = json!(quote);
    let report = Batch::parse(&source.to_string())?
        .final_report(&sales.to_string(), &review().to_string())?;
    assert!(report.summary.contains("Lead a"));
    for unsafe_text in [
        "example.org",
        "Hit me",
        "\u{1b}",
        "\u{202e}",
        "Georgia",
        "Pine Dental",
    ] {
        assert!(!report.summary.contains(unsafe_text));
    }
    assert_eq!(report.rows[0].name, name);
    assert_eq!(report.rows[0].quote, quote);
    Ok(())
}

#[test]
fn input_is_bounded_and_only_the_first_listing_for_each_key_counts() -> Result<()> {
    let mut source = serde_json::to_value(Batch::parse("demo")?)?;
    source["leads"][2]["key"] = json!(" BAY ");
    source["leads"][0]["evidence"] = json!(" ");
    let batch = Batch::parse(&source.to_string())?;
    assert_eq!(
        batch.sales_work().schema["properties"]["rows"]["items"]["properties"]["id"]["enum"],
        json!(["b"])
    );
    source["leads"][1]["evidence"] = json!("");
    assert!(Batch::parse(&source.to_string()).is_err());
    for (field, value) in [
        ("id", "a"),
        ("key", "  "),
        ("name", ""),
        ("id", "a b"),
        ("extra", "value"),
        ("evidence", &"x".repeat(1001)),
    ] {
        let mut invalid = serde_json::to_value(Batch::parse("demo")?)?;
        invalid["leads"][1][field] = json!(value);
        assert!(Batch::parse(&invalid.to_string()).is_err(), "{field}");
    }
    for invalid in [
        " demo ",
        r#"{"criterion":"keep","leads":[]}"#,
        r#"{"criterion":"keep","leads":[["a","b","c","d"]]}"#,
    ] {
        assert!(Batch::parse(invalid).is_err());
    }
    let leads: Vec<_> = (0..26)
        .map(|i| json!({"id":i.to_string(),"key":i.to_string(),"name":"Company","evidence":"FL"}))
        .collect();
    assert!(Batch::parse(&json!({"criterion":"FL","leads":leads}).to_string()).is_err());
    let input = json!({"criterion":"FL","leads":&leads[..25]});
    let batch = Batch::parse(&input.to_string())?;
    assert_eq!(serde_json::to_value(&batch)?, input);
    let mut sales = Vec::new();
    let mut review = Vec::new();
    for lead in &leads[..25] {
        sales.push(
            json!({"id":lead["id"],"verdict":"qualified","quote":"FL","reason":"Matches FL."}),
        );
        review.push(json!({"id":lead["id"],"verdict":"agree","note":""}));
    }
    let report = batch.final_report(
        &json!({"rows":sales}).to_string(),
        &json!({"rows":review}).to_string(),
    )?;
    assert_eq!(report.rows.len(), 25);
    assert_eq!(report.summary.matches("Company").count(), 3);
    assert!(report.summary.contains("25 qualified"));
    Ok(())
}
