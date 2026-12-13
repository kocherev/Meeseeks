use super::*;

pub(super) fn check() {
    owner();
}

fn owner() {
    let temp = memory::profile();
    let home = temp.path();
    let server = serve(home);
    let dir = home.join("phone");
    let phone = dir.to_str().unwrap();
    run(home, &["pair", phone]);
    let read = json!({"op":"library_owner","request":"list","operation":{"kind":"skills"}});
    let send = |body, code| send_request(home, phone, body, code, true);
    device_request(home, phone, read.clone(), 426);
    let library = send(read.clone(), 200);
    assert_eq!(library["request"], "list");
    assert_eq!(library["response"]["kind"], "skills");
    let data = &library["response"]["data"];
    assert_eq!(data["catalog"].as_array().unwrap().len(), 3);
    assert_eq!(
        data["snapshot"],
        json!({"revision":0,"installed":[],"assignments":[]})
    );
    let settings = || {
        query(home, &["memory", "settings", "chad"])["context_revision"]
            .as_i64()
            .unwrap()
    };
    let before = settings();
    let change = json!({"op":"library_owner","request":"add","operation":{"kind":"skill","expected_revision":0,
        "change":{"action":"add","agent":"sales","id":"quote-comparison","version":"1.0.0","group":"Pricing"}}});
    let reply = send(change.clone(), 200);
    assert_eq!(reply["response"]["data"]["revision"], 1);
    assert_eq!(reply["response"]["data"]["agent"], "sales");
    assert!(reply["response"]["data"]["actor"].is_null());
    assert_eq!(settings(), before + 1);
    let mut stale = change.clone();
    stale["request"] = json!("another");
    send(stale, 409);
    let mut bad = read.clone();
    bad["request"] = json!("bad/request");
    send(bad, 400);
    send(
        json!({"op":"library_owner","request":"feeds","operation":{"kind":"connections"}}),
        200,
    );
    send(
        json!({"op":"library_owner","request":"fake","operation":{"kind":"connection","expected_revision":0,
        "change":{"agent":"sales","id":"prices","enabled":true}}}),
        400,
    );
    assert_eq!(query(home, &["jobs"]), json!([]));
    drop(server);
    let _restart = serve(home);
    assert_eq!(send(change, 200), reply);
    assert_eq!(settings(), before + 1);
    let data = &send(read.clone(), 200)["response"]["data"];
    assert_eq!(
        data["snapshot"]["assignments"],
        json!([{"agent":"sales","id":"quote-comparison","version":"1.0.0","group":"Pricing","enabled":true}])
    );
    assert!(data["snapshot"]["installed"][0].get("content").is_none());
    let audit = send(
        json!({"op":"library_owner","request":"log","operation":{"kind":"skill_audit","limit":1}}),
        200,
    );
    assert_eq!(
        audit["response"]["data"],
        json!([reply["response"]["data"]])
    );
    let pairing: Value =
        serde_json::from_slice(&fs::read(dir.join("pairing-v2.json")).unwrap()).unwrap();
    let id = meeseeks_device::fingerprint(pairing["token"].as_str().unwrap());
    run(home, &["revoke", &id]);
    send(read, 401);
    assert_eq!(query(home, &["jobs"]), json!([]));
}
