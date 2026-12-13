use super::*;

pub(super) fn check() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    fs::set_permissions(home, Permissions::from_mode(0o700)).unwrap();
    let server = serve(home);
    let status = query(home, &["status"]);
    assert_eq!(status["reminders"], json!({"enabled":0,"paused":0}));
    assert_eq!(
        status["memory"],
        json!({"configured":false, "chat_queries":false})
    );
    let clients = [home.join("mac"), home.join("phone")];
    let [mac, phone] = clients.each_ref().map(|dir| dir.to_str().unwrap());
    for dir in [mac, phone] {
        run(home, &["pair", dir]);
        run(home, &["device", dir, "sync"]);
    }
    for flag in [false, true] {
        device_request(
            home,
            phone,
            json!({
                "op":"submit","request":"wrong-command","prompt":"hello","reminder":flag
            }),
            400,
        );
    }
    drop(server);

    let prompt = "/remind in 2s Check the kettle";
    let queued = query(
        home,
        &["device", phone, "queue", "--agent", "sales", prompt],
    );
    let request = queued["request"].as_str().unwrap();
    let server = serve(home);
    assert_eq!(query(home, &["device", phone, "sync"])["sent"], 1);
    let receipt = || {
        query(
            home,
            &["submit", "--agent", "sales", "--id", request, prompt],
        )
    };
    let first = receipt();
    assert_eq!(first["status"], "complete");
    assert_eq!(first["id"], 1);
    assert!(
        query(home, &["job", "1"])["output"]
            .as_str()
            .unwrap()
            .contains("Reminder 1")
    );
    drop(server);

    let server = serve(home);
    until(|| query(home, &["jobs"]).as_array().unwrap().len() == 2);
    drop(server);
    let _server = serve(home);
    assert_eq!(first, receipt());
    let mut snapshots = Vec::new();
    for device in [phone, mac] {
        assert_eq!(query(home, &["device", device, "sync"])["sent"], 0);
        let history = query(home, &["device", device, "history", "--agent", "sales"]);
        assert_eq!(history.as_array().unwrap().len(), 2);
        assert_eq!(history[0]["output"], "Reminder · Check the kettle");
        assert_eq!(query(home, &["device", device, "history"]), json!([]));
        snapshots.push(history);
    }
    assert_eq!(snapshots[0], snapshots[1]);
    assert_eq!(query(home, &["jobs"]).as_array().unwrap().len(), 2);
    println!(
        "One offline reminder survived two restarts, a retry and sync to both clients without Codex."
    );
}
