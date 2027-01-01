use serde_json::{Value, json};

use crate::Host;

struct App {
    host: Host,
    _dir: tempfile::TempDir,
}

fn app() -> App {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path(), "phone", "android", "0").unwrap();
    App { host, _dir: dir }
}

impl App {
    fn raw(&self, c: Value) -> Value {
        serde_json::from_str(&self.host.call(&c.to_string())).unwrap()
    }

    fn ok(&self, c: Value) -> Value {
        let mut v = self.raw(c.clone());
        assert!(v.get("ok").is_some(), "{c} gave {v}");
        v["ok"].take()
    }

    fn id(&self, c: Value) -> Value {
        self.ok(c)["id"].clone()
    }

    fn titles(&self, c: Value) -> Vec<String> {
        self.ok(c)["sections"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|s| s["rows"].as_array().unwrap().clone())
            .map(|r| {
                let pad = "  ".repeat(r["depth"].as_u64().unwrap() as usize);
                format!("{pad}{}", r["title"].as_str().unwrap())
            })
            .collect()
    }
}

#[test]
fn add_and_edit_a_task() {
    let a = app();
    let tag = a.id(json!({"cmd": "add_tag", "name": "Office"}));
    let id = a.id(
        json!({"cmd": "add", "title": "Call Budi #office", "note": "about rent",
        "due": "2030-01-02", "flagged": true}),
    );
    let t = a.ok(json!({"cmd": "task", "id": id}));
    assert_eq!(t["title"], "Call Budi");
    assert_eq!(t["note"], "about rent");
    assert_eq!(t["due"], "2030-01-02");
    assert_eq!(t["tags"][0]["id"], tag);

    a.ok(json!({"cmd": "edit", "id": id, "set": {
        "due": null, "energy": "low",
        "repeat": {"unit": "week", "interval": 2, "from": "completion"}}}));
    let t = a.ok(json!({"cmd": "task", "id": id}));
    assert_eq!(t["due"], Value::Null);
    assert_eq!(t["energy"], "low");
    assert_eq!(t["repeat"]["interval"], 2);

    let bad = a.raw(json!({"cmd": "edit", "id": id, "set": {"title": "x", "due": "soon"}}));
    assert!(bad["error"].is_string());
    assert_eq!(a.ok(json!({"cmd": "task", "id": id}))["title"], "Call Budi");
}

#[test]
fn a_new_task_goes_below_the_selected_one() {
    let a = app();
    let p = a.id(json!({"cmd": "add_project", "name": "House"}));
    let one = a.id(json!({"cmd": "add", "title": "one", "parent": p,
        "start": "2030-01-01", "due": "2030-01-02"}));
    let step = a.id(json!({"cmd": "add", "title": "step", "parent": one}));
    a.id(json!({"cmd": "add", "title": "last", "parent": p}));

    let below =
        |id: &Value, outline: bool| a.ok(json!({"cmd": "new_below", "id": id, "outline": outline}));
    let b = below(&one, true);
    assert_eq!((&b["parent"]["id"], &b["after"]), (&p, &one));
    assert_eq!(
        (&b["start"], &b["due"]),
        (&json!("2030-01-01"), &json!("2030-01-02"))
    );
    // Beside a step: a step of the same task, in every view.
    for outline in [true, false] {
        let b = below(&step, outline);
        assert_eq!((&b["parent"]["id"], &b["after"]), (&one, &step));
        assert_eq!(b["due"], Value::Null, "it follows, as the step does");
    }
    // A project: in it, last, without dates.
    let b = below(&p, true);
    assert_eq!(
        (&b["parent"]["id"], &b["after"], &b["due"]),
        (&p, &Value::Null, &Value::Null)
    );

    // Two in a row, the second one after an id chosen before it was stored.
    let two = "6f0c2c56-6f0a-4a53-9d0a-0d9a4f1f7b11";
    assert_eq!(
        a.id(json!({"cmd": "add", "id": two, "title": "two", "parent": p, "after": one})),
        two
    );
    a.id(json!({"cmd": "add", "title": "three", "parent": p, "after": two}));
    let list = json!({"cmd": "view", "view": "projects", "inside": p, "show": {"deferred": "all"}});
    assert_eq!(a.titles(list), ["one", "  step", "two", "three", "last"]);
    // An id that is taken never replaces the task that has it.
    assert_ne!(
        a.id(json!({"cmd": "add", "id": two, "title": "again"})),
        two
    );
}

#[test]
fn a_nested_action_follows_until_it_has_dates_of_its_own() {
    let a = app();
    let top = a.id(json!({"cmd": "add", "title": "top", "due": "2030-01-20"}));
    let step = a.id(json!({"cmd": "add", "title": "step", "parent": top}));
    let task = || a.ok(json!({"cmd": "task", "id": step}));
    let set = |due: Value| a.ok(json!({"cmd": "edit", "id": step, "set": {"due": due}}));
    let t = task();
    assert_eq!(
        (&t["due"], &t["due_follows"]),
        (&json!("2030-01-20"), &json!(true))
    );
    assert_eq!(
        (&t["start"], &t["start_follows"]),
        (&Value::Null, &json!(false))
    );
    set(json!("2030-01-10"));
    let t = task();
    assert_eq!(
        (&t["due"], &t["due_follows"]),
        (&json!("2030-01-10"), &json!(false))
    );
    set(Value::Null);
    assert_eq!(task()["due"], "2030-01-20");
    // Energy is still its top-level action's.
    assert_eq!(t["owns_energy"], false);
    assert!(
        a.raw(json!({"cmd": "edit", "id": step, "set": {"energy": "low"}}))["error"].is_string()
    );
}

#[test]
fn completing_asks_about_open_steps_and_undoes_as_one_step() {
    let a = app();
    let top = a.id(json!({"cmd": "add", "title": "top"}));
    a.id(json!({"cmd": "add", "title": "step", "parent": top}));
    let r = a.ok(json!({"cmd": "status", "id": top, "want": "completed"}));
    assert_eq!(r["confirm"], 1);
    let r = a.ok(json!({"cmd": "status", "id": top, "want": "completed", "confirmed": true}));
    let hidden = json!({"cmd": "view", "view": "inbox", "show": {"completed": "hide"}});
    assert!(a.titles(hidden.clone()).is_empty());
    let kept =
        json!({"cmd": "view", "view": "inbox", "show": {"completed": "hide"}, "kept": [top]});
    assert_eq!(a.titles(kept), ["top", "  step"]);
    a.ok(json!({"cmd": "undo", "step": r["step"]}));
    assert_eq!(a.titles(hidden), ["top", "  step"]);
}

#[test]
fn a_project_page_and_a_tag_page_show_what_is_inside() {
    let a = app();
    let f = a.id(json!({"cmd": "add_folder", "name": "Work"}));
    let p = a.id(json!({"cmd": "add_project", "name": "Site", "folder": f}));
    let q = a.id(json!({"cmd": "add_project", "name": "Other", "folder": f}));
    let tag = a.id(json!({"cmd": "add_tag", "name": "Desk"}));
    let one = a.id(json!({"cmd": "add", "title": "one", "parent": p, "tags": [tag]}));
    a.id(json!({"cmd": "add", "title": "sub", "parent": one}));
    a.id(json!({"cmd": "add", "title": "elsewhere", "parent": q}));
    assert_eq!(
        a.titles(json!({"cmd": "view", "view": "projects", "inside": p})),
        ["one", "  sub"]
    );
    assert_eq!(
        a.titles(json!({"cmd": "view", "view": "tags", "inside": tag})),
        ["one", "  sub"]
    );
    let lines = a.ok(json!({"cmd": "outline"}));
    assert_eq!(lines[0]["folder"], true);
    assert_eq!(lines[1]["count"], 2);
    assert!(a.raw(json!({"cmd": "delete_folder", "id": f}))["error"].is_string());
}

#[test]
fn moving_by_one_place_and_deleting() {
    let a = app();
    let one = a.id(json!({"cmd": "add", "title": "one"}));
    let two = a.id(json!({"cmd": "add", "title": "two"}));
    let inbox = json!({"cmd": "view", "view": "inbox"});
    a.ok(
        json!({"cmd": "place", "id": two, "what": "task", "side": "before",
        "target": one, "target_what": "task"}),
    );
    assert_eq!(a.titles(inbox.clone()), ["two", "one"]);
    a.ok(json!({"cmd": "delete", "id": two}));
    assert_eq!(a.titles(inbox.clone()), ["one"]);
    assert_eq!(a.ok(json!({"cmd": "deleted"}))[0]["title"], "two");
    a.ok(json!({"cmd": "restore", "id": two}));
    assert_eq!(a.titles(inbox), ["two", "one"]);
}

#[test]
fn data_survives_reopening_and_sync_is_off_at_first() {
    let dir = tempfile::tempdir().unwrap();
    let open = || Host::open(dir.path(), "phone", "android", "0").unwrap();
    open().call(r#"{"cmd": "add", "title": "kept"}"#);
    let h = open();
    assert!(
        h.call(r#"{"cmd": "view", "view": "inbox"}"#)
            .contains("kept")
    );
    let id = std::fs::read_to_string(dir.path().join("device-id")).unwrap();
    open();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("device-id")).unwrap(),
        id
    );
    assert_eq!(h.call(r#"{"cmd": "sync"}"#), r#"{"ok":{"state":"off"}}"#);
    assert!(h.call("nonsense").contains("error"));
}

#[test]
fn a_cancelled_sign_in_ends() {
    let a = app();
    let url = a.ok(json!({"cmd": "sign_in_start"}))["url"].clone();
    assert!(url.as_str().unwrap().contains("code_challenge"));
    a.ok(json!({"cmd": "sign_in_cancel"}));
    let r = a.ok(json!({"cmd": "sign_in_wait"}));
    assert_eq!(r["cancelled"], true);
}

#[test]
fn focus_narrows_all_but_the_inbox() {
    let a = app();
    let work = a.id(json!({"cmd": "add_folder", "name": "Work"}));
    let acme = a.id(json!({"cmd": "add_project", "name": "Acme", "folder": work}));
    let house = a.id(json!({"cmd": "add_project", "name": "House"}));
    let call = a.id(json!({"cmd": "add", "title": "call", "parent": acme, "flagged": true}));
    a.id(json!({"cmd": "add", "title": "paint", "parent": house, "flagged": true}));
    a.id(json!({"cmd": "add", "title": "milk", "flagged": true}));

    let view = |v: &str, f: &Value| a.titles(json!({"cmd": "view", "view": v, "focus": f}));
    assert_eq!(view("flagged", &Value::Null).len(), 3);
    assert_eq!(view("flagged", &work), ["call"]);
    assert_eq!(view("flagged", &house), ["paint"]);
    assert_eq!(view("inbox", &house), ["milk"]);
    // The page of a project opened from the search, outside the focus.
    let page = json!({"cmd": "view", "view": "projects", "inside": acme, "focus": house});
    assert_eq!(a.titles(page), ["call"]);

    let names = |f: &Value| -> Vec<Value> {
        let lines = a.ok(json!({"cmd": "outline", "focus": f}));
        let lines = lines.as_array().unwrap();
        lines.iter().map(|l| l["name"].clone()).collect()
    };
    assert_eq!(names(&work), ["Work", "Acme"]);
    assert_eq!(names(&house), ["House"]);
    let counts = a.ok(json!({"cmd": "counts", "focus": work}));
    assert_eq!(
        (&counts["flagged"], &counts["inbox"]),
        (&json!(1), &json!(1))
    );

    let named = |id: &Value| a.ok(json!({"cmd": "focused", "id": id}));
    assert_eq!(named(&work)["title"], "Work");
    assert_eq!(named(&acme)["is_project"], true);
    assert_eq!(named(&call), Value::Null);
    a.ok(json!({"cmd": "delete", "id": house}));
    assert_eq!(named(&house), Value::Null);
}
