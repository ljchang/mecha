//! `mecha imagelearn calibrate --report`, end to end against a throwaway
//! home: the feature's refusal, and the table read from the two files the
//! store keeps, with no provider configured, since a report asks nothing.
use std::process::Command;

fn mecha(home: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mecha"))
        .args(args)
        .env("MECHA_HOME", home)
        .env("MECHA_SESSION_KIND", "test")
        .output()
        .unwrap()
}

struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sha(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

#[test]
fn a_report_reads_the_store_and_asks_nothing() {
    let home = std::env::temp_dir().join(format!("mecha-calibrate-cli-{}", std::process::id()));
    let _cleanup = Cleanup(home.clone());
    std::fs::create_dir_all(home.join("imagelearn/judged")).unwrap();
    let config = |on: bool| {
        std::fs::write(
            home.join("config.toml"),
            format!("[features]\nimage = true\nimage_learning = {on}\n"),
        )
        .unwrap();
    };

    // Off: the verb says which switch, and reads nothing.
    config(false);
    let off = mecha(&home, &["imagelearn", "calibrate", "--report"]);
    assert!(!off.status.success());
    let said = String::from_utf8_lossy(&off.stderr);
    assert!(
        said.contains("mecha features enable image_learning"),
        "{said}"
    );

    // On: two liked pictures and one faulted for an extra person, two of
    // them judged.
    config(true);
    let tap = |n: u8, kind: &str, reason: &str| {
        format!(
            "{{\"sha\":\"{}\",\"surface\":\"persona\",\"persona\":\"mara\",\"chat\":\"c1\",\
             \"kind\":\"{kind}\"{reason},\"at\":\"2026-12-13T00:00:00Z\"}}\n",
            sha(n)
        )
    };
    std::fs::write(
        home.join("imagelearn/events.jsonl"),
        [
            tap(1, "up", ""),
            tap(2, "down", ",\"reason\":\"extra_person\""),
            tap(3, "up", ""),
        ]
        .concat(),
    )
    .unwrap();
    let reading = |n: u8, asked: u32| {
        format!(
            "{{\"sha\":\"{}\",\"battery\":\"picture-judges-1\",\"judges\":\"replay-judges-2\",\
             \"at\":\"2026-12-13T00:00:00Z\",\"people\":1,\"asked\":{asked},\"faces\":1}}\n",
            sha(n)
        )
    };
    std::fs::write(
        home.join("imagelearn/judged/picture-judges-1.jsonl"),
        [reading(1, 1), reading(2, 2)].concat(),
    )
    .unwrap();

    let out = mecha(&home, &["imagelearn", "calibrate", "--report", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let table: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(table["rated"], 3);
    assert_eq!(table["liked"], 2);
    assert_eq!(table["faulted"]["extra_person"], 1);
    assert_eq!(table["unjudged"], 1);
    // SAM's count leads the list, and with no count in the readings it
    // has scored nothing: unmeasured, never a pass.
    let counted = &table["rows"][0];
    assert_eq!(counted["judge"], "people_counted");
    assert_eq!(counted["caught"]["of"], 0);
    assert_eq!(counted["false_alarms"]["of"], 0);
    let asked = &table["rows"][1];
    assert_eq!(asked["judge"], "people_asked");
    assert_eq!(asked["caught"]["hits"], 1);
    assert_eq!(asked["caught"]["of"], 1);
    assert_eq!(asked["false_alarms"]["hits"], 0);
    assert_eq!(asked["false_alarms"]["of"], 1);
    assert_eq!(asked["gate"], "unmeasured");

    // In words, the same counts and nothing else of the store's.
    let out = mecha(&home, &["imagelearn", "calibrate", "--report"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("rated pictures: 3 (2 liked, 1 faulted"),
        "{text}"
    );
    assert!(!text.contains(&sha(1)), "{text}");
}
