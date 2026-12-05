//! The core loop below `--root`: plan, apply, nothing to do, and the
//! files a generation leaves in the root.

mod support;

use support::pkg;

fn hello() -> support::Pkg {
    pkg("hello", "1.0")
        .file("usr/bin/hello", b"#!/bin/sh\necho hello\n")
        .file("etc/hello.conf", b"greeting = hello\n")
}

#[test]
fn apply_builds_activates_and_makes_the_generation_the_default() {
    let fx = fixture!(hello());
    fx.configure(", hello", "");

    let plan = fx.laft(&["plan", "--json"]).expect(0).json();
    assert_eq!(plan["laft_json"], 1);
    let added: Vec<&str> = plan["views"]["system"]["added"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|p| p["name"].as_str().expect("a name"))
        .collect();
    assert!(
        added.contains(&"hello") && added.contains(&"linux"),
        "{plan}"
    );
    assert!(
        !fx.root().join("laft/gens/1").exists(),
        "plan builds nothing"
    );

    let run = fx.laft(&["apply", "-y"]).expect(0);
    assert!(run.stdout.contains("+ hello"), "{}", run.stdout);
    let root = fx.root();
    assert!(root.join("laft/gens/1/usr/bin/hello").exists());
    assert_eq!(
        std::fs::read_link(root.join("laft/gens/default")).expect("a link"),
        std::path::Path::new("1")
    );
    assert_eq!(
        std::fs::read_link(root.join("etc/hello.conf")).expect("managed"),
        std::path::Path::new("/etc/static/hello.conf")
    );
    assert!(fx.read("etc/passwd").contains("root:x:0:0:"));
    assert!(
        fx.read("boot/limine.conf").contains("Laft 1"),
        "{}",
        fx.read("boot/limine.conf")
    );

    let again = fx.laft(&["apply", "-y"]).expect(0);
    assert!(
        again.stdout.contains("system is up to date"),
        "{}",
        again.stdout
    );
    fx.laft(&["plan", "--exit-code"]).expect(0);
}

#[test]
fn view_build_dry_run_syncs_before_selecting_all_views() {
    let fx = fixture!(hello());
    fx.configure("", "  view dev { packages = [hello] }");

    let plan = fx
        .laft(&["view", "build", "--dry-run", "--json"])
        .expect(0)
        .json();
    assert!(
        plan["views"]["dev"]["added"]
            .as_array()
            .expect("packages added to the view")
            .iter()
            .any(|package| package["name"] == "hello"),
        "{plan}"
    );
    assert!(!fx.root().join("laft/gens/1").exists());
}

#[test]
fn view_build_syncs_before_rebuilding_all_views_and_respects_named_selection() {
    let fx = fixture!(hello());
    fx.configure(
        "",
        "  view dev { packages = [hello] }\n  view tools { packages = [hello] }",
    );

    fx.laft(&["view", "build", "-y"]).expect(0);
    let views = |generation| {
        let record: serde_json::Value =
            serde_json::from_str(&fx.read(&format!("laft/gens/{generation}/gen.json")))
                .expect("a generation record");
        record["views"].clone()
    };
    let initial = views(1);

    fx.laft(&["view", "build", "dev", "-y"]).expect(0);
    let named = views(2);
    assert_ne!(named["dev"], initial["dev"]);
    assert_eq!(named["tools"], initial["tools"]);

    fx.laft(&["plan", "--exit-code"]).expect(0);
    let plan = fx
        .laft(&["view", "build", "--dry-run", "--json"])
        .expect(0)
        .json();
    assert_eq!(plan["generation"], 3);
    assert!(!fx.root().join("laft/gens/3").exists());

    fx.laft(&["view", "build", "-y"]).expect(0);
    let all = views(3);
    assert_ne!(all["dev"], named["dev"]);
    assert_ne!(all["tools"], named["tools"]);
}

#[test]
fn upgrade_rollback_and_gc_move_between_generations() {
    let fx = fixture!(hello());
    fx.configure(", hello", "");
    fx.laft(&["apply", "-y", "-m", "first"]).expect(0);
    fx.publish(vec![
        pkg("hello", "2.0")
            .file("usr/bin/hello", b"#!/bin/sh\necho hello 2\n")
            .file("etc/hello.conf", b"greeting = hello 2\n"),
    ]);

    let kept = fx.laft(&["apply", "-y"]).expect(0);
    assert!(
        kept.stdout.contains("system is up to date"),
        "installed versions are kept"
    );
    fx.laft(&["plan", "--upgrade", "--refresh", "--exit-code"])
        .expect(12);
    let dry = fx.laft(&["upgrade", "hello", "--dry-run"]).expect(0);
    assert!(
        dry.stdout.contains("1.0-r1 \u{2192} 2.0-r1"),
        "a dry run keeps the upgrade selection: {}",
        dry.stdout
    );
    fx.laft(&["view", "build", "nonexistent", "--dry-run"])
        .expect(2);
    let upgraded = fx.laft(&["upgrade", "-y", "--diff"]).expect(0);
    assert!(
        upgraded
            .stdout
            .contains("--- /etc/hello.conf\n+++ /etc/hello.conf\n@@ -1,1 +1,1 @@\n-greeting = hello\n+greeting = hello 2\n"),
        "{}",
        upgraded.stdout
    );
    assert!(upgraded.stdout.contains("hello"), "{}", upgraded.stdout);
    assert!(
        upgraded.stdout.contains("1.0-r1 \u{2192} 2.0-r1"),
        "{}",
        upgraded.stdout
    );
    assert_eq!(fx.etc("hello.conf"), "greeting = hello 2\n");

    let list = fx.laft(&["gens", "list", "--json"]).expect(0).json();
    let gens = list["generations"].as_array().expect("a list");
    assert_eq!(gens.len(), 2);
    assert_eq!(gens[0]["generation"], 2);
    assert_eq!(gens[0]["flags"], serde_json::json!(["*", "d"]));
    assert_eq!(gens[0]["parent"], 1);
    assert_eq!(gens[1]["message"], "first");

    fx.laft(&["rollback", "-y"]).expect(0);
    assert_eq!(fx.etc("hello.conf"), "greeting = hello\n");
    let list = fx.laft(&["gens", "list"]).expect(0);
    let first = list.stdout.lines().nth(1).expect("a row");
    assert!(first.starts_with("2 "), "newest first: {}", list.stdout);
    let one = list.stdout.lines().nth(2).expect("a row");
    assert!(one.starts_with("1    * d"), "{}", list.stdout);

    fx.laft(&["upgrade", "-y"]).expect(0);
    let dry = fx
        .laft(&[
            "gc",
            "--dry-run",
            "--keep-generations",
            "1",
            "--keep-days",
            "0",
        ])
        .expect(0);
    assert!(
        dry.stdout.contains("would remove 2 generations"),
        "{}",
        dry.stdout
    );
    assert!(fx.root().join("laft/gens/2").exists());
    let gc = fx
        .laft(&[
            "gc",
            "--keep-generations",
            "1",
            "--keep-days",
            "0",
            "--explain",
        ])
        .expect(0);
    assert!(
        gc.stdout
            .contains("removed 2 generations, 0 view versions, 1 store entry"),
        "{}",
        gc.stdout
    );
    assert!(gc.stdout.contains("deleted  gen 2"), "{}", gc.stdout);
    assert!(gc.stdout.contains("deleted  hello 1.0-r1"), "{}", gc.stdout);
    assert!(!fx.root().join("laft/gens/2").exists());
    assert!(!fx.root().join("laft/gens/1").exists());
    assert!(fx.root().join("laft/gens/3").exists());
}

#[test]
fn json_output_is_a_document_or_a_stream_of_events() {
    let fx = fixture!(hello());
    fx.configure(", hello", "");
    let refused = fx.laft(&["apply", "--json"]).expect(2);
    let events = refused.events();
    assert_eq!(events.first().expect("a start event")["event"], "start");
    assert_eq!(events.last().expect("an error")["event"], "error");
    assert_eq!(events.last().expect("an error")["exit"], 2);
    assert!(!fx.root().join("laft/gens/1").exists());

    let run = fx
        .laft(&["apply", "--json", "-y", "--message-format", "json"])
        .expect(0);
    let events = run.events();
    assert_eq!(events[0]["event"], "start");
    assert_eq!(events[0]["laft_json"], 1);
    assert!(events.iter().any(|e| e["event"] == "plan"));
    let result = events.last().expect("a result");
    assert_eq!(result["event"], "result");
    assert_eq!(result["generation"], 1);
    assert_eq!(result["default"], true);
    for line in run.stderr.lines() {
        let diagnostic: serde_json::Value =
            serde_json::from_str(line).expect("JSON mode prints diagnostics, not progress");
        assert_eq!(diagnostic["code"], "C1304", "{line}");
        assert_eq!(diagnostic["severity"], "warning", "{line}");
    }

    for args in [
        &["gens", "list", "--json"][..],
        &["plan", "--json"],
        &["gens", "show", "1", "--json"],
    ] {
        let doc = fx.laft(args).expect(0).json();
        assert_eq!(doc["laft_json"], 1, "{args:?}");
    }
}

#[test]
fn exit_statuses_name_what_went_wrong() {
    let fx = fixture!(hello());
    fx.configure(", hello", "  hostname = 3");
    let config = fx.laft(&["plan"]).expect(11);
    assert!(config.stderr.contains("hostname"), "{}", config.stderr);

    fx.configure(", hello@9", "");
    let resolve = fx.laft(&["plan"]).expect(4);
    assert!(resolve.stderr.contains("error[S001]"), "{}", resolve.stderr);

    fx.configure(", missing-thing", "");
    let unknown = fx.laft(&["plan"]).expect(11);
    assert!(unknown.stderr.contains("C0901"), "{}", unknown.stderr);

    fx.configure(", hello", "");
    std::fs::write(fx.root().join("etc/hello.conf"), "mine\n").expect("writable");
    let conflict = fx.laft(&["apply", "-y"]).expect(6);
    assert!(
        conflict.stderr.contains("/etc/hello.conf"),
        "{}",
        conflict.stderr
    );
    assert_eq!(fx.etc("hello.conf"), "mine\n", "nothing was overwritten");
    assert!(
        fx.root().join("laft/gens/1/gen.json").exists(),
        "the generation was built"
    );

    fx.laft(&["apply", "-y", "--adopt", "/etc/hello.conf"])
        .expect(0);
    assert_eq!(fx.etc("hello.conf.laft-orig"), "mine\n");
    assert_eq!(fx.etc("hello.conf"), "greeting = hello\n");

    fx.configure(", hello", "  timezone = \"Europe/Oslo\"");
    fx.laft(&["apply"]).expect(2);
    fx.laft(&["plan", "--exit-code"]).expect(12);
}

#[test]
fn a_busy_lock_fails_with_no_wait() {
    let fx = fixture!(hello());
    fx.configure(", hello", "");
    fx.laft(&["apply", "-y"]).expect(0);
    let lock = fx.root().join("laft/state/lock");
    let Ok(mut holder) = std::process::Command::new("flock")
        .args(["--exclusive", "--close", support::s(&lock), "sleep", "30"])
        .spawn()
    else {
        println!("skipping: the host has no flock command");
        return;
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    let busy = fx.laft(&["gc", "--no-wait"]);
    let _ = holder.kill();
    let _ = holder.wait();
    let busy = busy.expect(7);
    assert!(
        busy.stderr.contains("the lock is held by"),
        "{}",
        busy.stderr
    );
    fx.laft(&["gc", "--no-wait"]).expect(0);
}
