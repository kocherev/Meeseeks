use super::*;

pub(super) fn check() {
    let temp = memory::profile();
    let home = temp.path();
    let _server = serve(home);
    let dir = home.join("phone");
    let device = dir.to_str().unwrap();
    run(home, &["pair", device]);
    let settings = query(home, &["memory", "settings", "chad"]);
    assert_eq!(settings["context_version"], 3);
    for context in [
        Value::Null,
        json!({"version":2,"roster_revision":1}),
        json!({"version":3}),
        json!({"version":3,"roster_revision":0}),
    ] {
        send_request(
            home,
            device,
            json!({
                "op":"submit","request":"bad","prompt":"Ask Sales to compare A and B",
                "reminder_tools":true,"agent_tools":2,"context":context
            }),
            400,
            true,
        );
    }
    assert_eq!(query(home, &["jobs"]), json!([]));
}
