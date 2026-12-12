use super::*;

pub(super) fn check() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), home.join("codex")).unwrap();
    fs::write(home.join("instructions.md"), "Private chat canary").unwrap();
    let server = serve(home);
    let device = home.join("viewer");
    let device = device.to_str().unwrap();
    run(home, &["pair", device]);
    // Keep Chad busy until we stop the service with only the review left to do.
    assert_eq!(query(home, &["submit", "interrupted"])["id"], 1);
    until(|| home.join("sends").exists());
    let mut stream = UnixStream::connect(home.join("core.sock")).unwrap();
    stream.shutdown(std::net::Shutdown::Read).unwrap();
    writeln!(
        stream,
        "{}",
        json!({"op":"submit","request":"run-1","prompt":"/qualify demo"})
    )
    .unwrap();
    until(|| query(home, &["jobs"]).as_array().unwrap().len() >= 2);
    drop(stream);
    assert_eq!(
        query(home, &["submit", "--id", "run-1", "/qualify demo"])["id"],
        2
    );
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 3);
    until(|| query(home, &["job", "3"])["status"] == "complete");
    assert_eq!(query(home, &["job", "2"])["status"], "queued");
    assert!(query(home, &["report", "2"])["result"].is_null());
    drop(server);

    let mut server = serve(home);
    let result = run(home, &["wait", "2"]);
    assert!(result.contains("1 qualified") && result.contains("Bay Dental"));
    assert_eq!(
        query(home, &["submit", "--id", "run-1", "/qualify demo"])["id"],
        2
    );
    let report = query(home, &["report", "2"]);
    assert_eq!(report["batch"]["leads"].as_array().unwrap().len(), 4);
    let rows = report["result"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1]["reason"], "Georgia is outside Florida.");
    assert_eq!(rows[2]["duplicate_of"], "a");
    assert_eq!(rows[3]["verdict"], "review");
    assert_eq!(query(home, &["report", "3"]), report);
    assert_eq!(
        fs::read_to_string(home.join("sends-sales")).unwrap(),
        "batch\n"
    );
    assert_eq!(
        fs::read_to_string(home.join("sends")).unwrap(),
        "interrupted\nbatch\n"
    );
    device_request(home, device, json!({"op":"report","id":2}), 401);
    run(home, &["device", device, "sync"]);
    let cached = run(home, &["device", device, "history"]);
    assert!(
        cached.contains("Bay Dental")
            && !cached.contains("outputSchema")
            && !cached.contains("verdict")
    );

    fs::write(home.join("wrong-quote"), b"").unwrap();
    let invalid = device_request(
        home,
        device,
        json!({"op":"submit","request":"run-2","prompt":"/qualify demo"}),
        200,
    );
    assert_eq!(invalid["id"], 4);
    until(|| query(home, &["job", "4"])["status"] == "attention");
    let report = query(home, &["report", "4"]);
    assert_eq!(report["sales_status"], "attention");
    assert!(report["result"].is_null());
    assert!(report["sales_output"].as_str().unwrap().contains("Miami"));
    assert_eq!(
        fs::read_to_string(home.join("sends")).unwrap(),
        "interrupted\nbatch\n"
    );
    fs::remove_file(home.join("wrong-quote")).unwrap();

    fs::write(home.join("hold-sales"), b"").unwrap();
    assert_eq!(query(home, &["submit", "/qualify demo"])["id"], 6);
    until(|| home.join("sales-waiting").exists());
    device_request(home, device, json!({"op":"cancel","id":6}), 200);
    until(|| query(home, &["job", "7"])["status"] == "failed");
    assert_eq!(query(home, &["job", "6"])["status"], "failed");
    assert!(query(home, &["report", "6"])["result"].is_null());
    assert_eq!(
        fs::read_to_string(home.join("sends")).unwrap(),
        "interrupted\nbatch\n"
    );
    assert_eq!(query(home, &["submit", "ordinary"])["id"], 8);
    assert_eq!(run(home, &["wait", "8"]).trim(), "answered ordinary");
    assert_eq!(
        query(home, &["submit", "--agent", "sales", "first"])["id"],
        9
    );
    assert_eq!(run(home, &["wait", "9"]).trim(), "sales answered first");
    run(home, &["stop"]);
    until(|| server.0.try_wait().unwrap().is_some());
    println!(
        "Qualification recovered after Sales. One Sales turn, one Chad review, four rows. Bad citations and cancellation stopped the review."
    );
    println!("{}", result.trim());
}

pub(super) fn reply(home: &Path, sales: bool, params: &Value) -> String {
    let rows = &params["outputSchema"]["properties"]["rows"];
    let prompt = params["input"][0]["text"].as_str().unwrap();
    assert!(prompt.contains("Tampa, Florida"));
    if sales {
        assert_eq!(rows["minItems"], 2);
        assert!(!prompt.contains("Oak Dental"));
        let quote = if home.join("wrong-quote").exists() {
            "Miami"
        } else {
            "Located in Tampa, Florida."
        };
        json!({"rows":[
            {"id":"a","verdict":"qualified","quote":quote,"reason":"Tampa is in Florida."},
            {"id":"b","verdict":"rejected","quote":"Located in Atlanta, Georgia.","reason":"Georgia is outside Florida."}
        ]}).to_string()
    } else {
        assert_eq!(rows["minItems"], 4);
        assert!(prompt.contains("Oak Dental") && prompt.contains("Georgia is outside Florida."));
        let rows = ["a", "b", "c", "d"].map(|id| json!({"id":id,"verdict":"agree","note":""}));
        json!({"rows":rows}).to_string()
    }
}
