use super::*;
use std::fs;

fn off(from: &str, to: &str, label: &str) -> config::DayOff {
    config::DayOff {
        from: from.into(),
        to: to.into(),
        label: label.into(),
    }
}

#[test]
fn day_off_rejects_bad_date() {
    let mut days = vec![];
    let e = add_day_off_to(&mut days, "2026-13-01", "2026-12-31", "").unwrap_err();
    assert_eq!(e.message, "Invalid date: 2026-13-01");
    assert!(days.is_empty());
}

#[test]
fn day_off_rejects_five_digit_years_and_pads_days() {
    let mut days = vec![];
    let e = add_day_off_to(&mut days, "2026-12-28", "10000-01-01", "").unwrap_err();
    assert_eq!(e.message, "Invalid date: 10000-01-01");
    add_day_off_to(&mut days, "2026-1-5", "2026-1-5", "").unwrap();
    assert_eq!(days, vec![off("2026-01-05", "2026-01-05", "")]);
}

#[test]
fn day_off_rejects_reversed_range() {
    let mut days = vec![];
    let e = add_day_off_to(&mut days, "2026-12-25", "2026-12-24", "").unwrap_err();
    assert_eq!(e.message, "\"From\" must not be after \"To\"");
}

#[test]
fn day_off_replaces_same_range_and_sorts() {
    let mut days = vec![
        off("2026-12-31", "2026-12-31", "NY"),
        off("2026-12-24", "2026-12-25", "a"),
    ];
    add_day_off_to(&mut days, "2026-12-24", "2026-12-25", "Vacation").unwrap();
    add_day_off_to(&mut days, "2026-12-01", "2026-12-01", "").unwrap();
    assert_eq!(
        days,
        vec![
            off("2026-12-01", "2026-12-01", ""),
            off("2026-12-24", "2026-12-25", "Vacation"),
            off("2026-12-31", "2026-12-31", "NY"),
        ]
    );
}

#[test]
fn day_off_trims_label() {
    let mut days = vec![];
    add_day_off_to(&mut days, "2026-12-31", "2026-12-31", "  New Year ").unwrap();
    assert_eq!(days, vec![off("2026-12-31", "2026-12-31", "New Year")]);
}

#[test]
fn remove_day_off_drops_matching_range_only() {
    let mut days = vec![
        off("2026-12-24", "2026-12-25", ""),
        off("2026-12-31", "2026-12-31", ""),
    ];
    remove_day_off_from(&mut days, "2026-12-24", "2026-12-25");
    remove_day_off_from(&mut days, "2027-01-01", "2027-01-01");
    assert_eq!(days, vec![off("2026-12-31", "2026-12-31", "")]);
}

#[test]
fn failed_lookup_is_not_repeated_for_a_while() {
    let failed = FailedLookups::default();
    let calls = std::cell::Cell::new(0);
    let lookup = |ok: bool| {
        failed.run("K-1", || {
            calls.set(calls.get() + 1);
            if ok { Ok(()) } else { Err("down".to_string()) }
        })
    };
    assert!(lookup(false).is_err());
    assert!(lookup(true).is_err());
    assert_eq!(calls.get(), 1);
    // Other keys are asked as usual.
    assert!(failed.run("K-2", || Ok(())).is_ok());
    // Once the backoff has passed it is asked again.
    let past = Instant::now().checked_sub(LOOKUP_BACKOFF).unwrap();
    lock(&failed.0).insert("K-1".into(), past);
    assert!(lookup(true).is_ok());
    assert_eq!(calls.get(), 2);
    assert!(lock(&failed.0).is_empty());
}

#[test]
fn open_url_allows_only_web_and_mail_links() {
    assert!(open_url_scheme_allowed("https://e.com/x"));
    assert!(open_url_scheme_allowed("HTTP://e.com"));
    assert!(open_url_scheme_allowed("mailto:a@b.c"));
    assert!(!open_url_scheme_allowed("javascript:alert(1)"));
    assert!(!open_url_scheme_allowed("file:///etc/passwd"));
    assert!(!open_url_scheme_allowed("#anchor"));
}

#[test]
fn plan_equality_detects_any_change() {
    let reuse = WorktreePlan::Reuse {
        path: PathBuf::from("/x"),
    };
    assert_eq!(reuse, reuse.clone());
    let other_path = WorktreePlan::Reuse {
        path: PathBuf::from("/y"),
    };
    assert_ne!(reuse, other_path);
    let conflict = WorktreePlan::Conflict { reason: "r".into() };
    assert_ne!(reuse, conflict);
    let plan: WorktreePlan = serde_json::from_str(&serde_json::to_string(&reuse).unwrap()).unwrap();
    assert_eq!(plan, reuse);
}

#[test]
fn jira_error_codes() {
    assert_eq!(CmdError::from(JiraError::Unauthorized).code, "auth");
    assert_eq!(CmdError::from(JiraError::Tls("x".into())).code, "tls");
    assert_eq!(CmdError::from(JiraError::Http(500)).code, "error");
    assert_eq!(CmdError::from(JiraError::Network("x".into())).code, "error");
    assert_eq!(CmdError::from(JiraError::Parse("x".into())).code, "error");
}

#[test]
fn errors_carry_stable_codes() {
    assert_eq!(CmdError::from("boom".to_string()).code, "error");
    assert_eq!(CmdError::plan_changed().code, "plan_changed");
    assert_eq!(
        jira_browse_url(" ", "K-1").unwrap_err().code,
        "not_configured"
    );
}

fn session_file(projects: &Path, cwd: &Path, id: &str) -> PathBuf {
    let proj = projects.join(sessions::encode_project_name(cwd));
    fs::create_dir_all(&proj).unwrap();
    let line = format!(
        "{{\"type\":\"user\",\"sessionId\":\"{id}\",\"cwd\":{},\"timestamp\":\"2026-01-01T10:00:00.000Z\",\"message\":{{\"content\":\"hi\"}}}}\n",
        serde_json::to_string(&cwd.to_string_lossy()).unwrap()
    );
    let p = proj.join(format!("{id}.jsonl"));
    fs::write(&p, line).unwrap();
    p
}

#[test]
fn deleted_chats_are_left_out() {
    let t = tempfile::tempdir().unwrap();
    let wt = t.path().join("worktrees");
    let projects = t.path().join("projects");
    session_file(&projects, &wt.join("K-1/r"), "a");
    session_file(&projects, &wt.join("K-1/r"), "b");
    let st = AppState::for_tests(wt);
    lock(&st.index).refresh(&projects, &st.worktrees);
    st.hidden_chats.put("a", &()).unwrap();
    let ids: Vec<String> = st.chats_of("K-1").into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["b"]);
    assert!(st.find_chat("a").is_none() && st.find_chat("b").is_some());
    assert_eq!(session_summaries(&st, &["K-1".into()])["K-1"].count, 1);
}

#[test]
fn refresh_notifies_only_on_change() {
    let t = tempfile::tempdir().unwrap();
    let wt = t.path().join("worktrees");
    let projects = t.path().join("projects");
    let st = AppState::for_tests(wt.clone());
    let notified = std::cell::Cell::new(0);
    let refresh = || {
        refresh_with(
            &st,
            |stamps| sessions::scan(&projects, &st.worktrees, stamps),
            || notified.set(notified.get() + 1),
        )
    };
    assert!(!refresh());
    assert_eq!(notified.get(), 0);
    let f = session_file(&projects, &wt.join("K-1/r"), "a");
    assert!(refresh());
    assert_eq!(notified.get(), 1);
    assert!(!refresh());
    assert_eq!(notified.get(), 1);
    fs::remove_file(f).unwrap();
    assert!(refresh());
    assert_eq!(notified.get(), 2);
}

#[test]
fn refreshes_are_serialized_across_scan_and_apply() {
    use std::sync::mpsc;
    use std::time::Duration;
    let t = tempfile::tempdir().unwrap();
    let wt = t.path().join("worktrees");
    let projects = t.path().join("projects");
    session_file(&projects, &wt.join("K-1/r"), "a");
    let st = Arc::new(AppState::for_tests(wt));
    let (in_scan_tx, in_scan_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let a = {
        let (st, projects) = (st.clone(), projects.clone());
        std::thread::spawn(move || {
            refresh_with(
                &st,
                |stamps| {
                    let scan = sessions::scan(&projects, &st.worktrees, stamps);
                    in_scan_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    scan
                },
                || {},
            )
        })
    };
    in_scan_rx.recv().unwrap();
    // A is between scan and apply; B must not snapshot until A applied.
    let b = {
        let (st, projects) = (st.clone(), projects.clone());
        std::thread::spawn(move || {
            let mut seen = 0;
            let changed = refresh_with(
                &st,
                |stamps| {
                    seen = stamps.len();
                    sessions::scan(&projects, &st.worktrees, stamps)
                },
                || {},
            );
            (seen, changed)
        })
    };
    std::thread::sleep(Duration::from_millis(150));
    release_tx.send(()).unwrap();
    assert!(a.join().unwrap());
    assert_eq!(b.join().unwrap(), (1, false));
}

#[test]
fn wait_burst_caps_a_continuous_burst() {
    use std::time::{Duration, Instant};
    let (tx, rx) = std::sync::mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let sender = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let _ = tx.send(());
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    };
    let start = Instant::now();
    wait_burst(&rx, Duration::from_millis(200), Duration::from_millis(600));
    let took = start.elapsed();
    stop.store(true, Ordering::SeqCst);
    sender.join().unwrap();
    assert!(took >= Duration::from_millis(600), "{took:?}");
    assert!(took < Duration::from_millis(1500), "{took:?}");
}

#[test]
fn wait_burst_ends_after_quiet_period_or_on_close() {
    use std::time::{Duration, Instant};
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let start = Instant::now();
    wait_burst(&rx, Duration::from_millis(100), Duration::from_secs(10));
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(100), "{took:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    drop(tx);
    let start = Instant::now();
    wait_burst(&rx, Duration::from_secs(5), Duration::from_secs(10));
    assert!(start.elapsed() < Duration::from_secs(1));
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
}

#[test]
fn checked_plan_refuses_a_changed_plan() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("wt");
    let repo = Repo {
        name: "a".into(),
        path: t.path().join("a"),
    };
    fs::create_dir_all(&repo.path).unwrap();
    git(&repo.path, &["init", "-b", "master"]);
    git(&repo.path, &["commit", "--allow-empty", "-m", "init"]);
    let confirmed = worktree::plan(&repo, "K-1", &root).unwrap();
    assert!(matches!(confirmed, WorktreePlan::AddNewBranch { .. }));
    assert_eq!(
        checked_plan(&repo, "K-1", &root, &confirmed).unwrap(),
        confirmed
    );
    assert_eq!(
        checked_plan(&repo, "..", &root, &confirmed)
            .unwrap_err()
            .code,
        "error"
    );
    git(&repo.path, &["branch", "K-1"]);
    assert!(matches!(
        worktree::plan(&repo, "K-1", &root).unwrap(),
        WorktreePlan::AddExistingBranch { .. }
    ));
    assert_eq!(
        checked_plan(&repo, "K-1", &root, &confirmed).unwrap_err(),
        CmdError::plan_changed()
    );
    assert!(!root.join("K-1").exists());
}

fn ev(n: &str, v: &str) -> EnvVar {
    EnvVar {
        name: n.into(),
        value: v.into(),
    }
}

#[test]
fn drops_rows_with_empty_name() {
    let got = env_map(vec![ev(" A ", " v "), ev("  ", "x")]).unwrap();
    assert_eq!(got, BTreeMap::from([("A".to_string(), " v ".to_string())]));
}

#[test]
fn rejects_duplicate_env_names() {
    assert_eq!(
        env_map(vec![ev("A", "1"), ev("A", "2")])
            .unwrap_err()
            .message,
        "Duplicate environment variable: A"
    );
}

#[test]
fn rejects_invalid_env_names() {
    assert_eq!(
        env_map(vec![ev("1X", "v")]).unwrap_err().message,
        "Invalid environment variable name: 1X"
    );
}

#[test]
fn rejects_zsh_reserved_env_names() {
    let err = env_map(vec![ev(" status ", "v")]).unwrap_err();
    assert_eq!(err.code, "reserved_var");
    assert_eq!(err.detail.as_deref(), Some("status"));
    assert_eq!(err.message, "Reserved shell variable: status");
}

#[test]
fn cmd_error_serializes_detail_only_when_set() {
    let plain = serde_json::to_value(CmdError::from("boom".to_string())).unwrap();
    assert_eq!(
        plain,
        serde_json::json!({"code": "error", "message": "boom"})
    );
    let reserved = serde_json::to_value(CmdError::reserved_var("PATH")).unwrap();
    assert_eq!(
        reserved,
        serde_json::json!({
            "code": "reserved_var",
            "message": "Reserved shell variable: PATH",
            "detail": "PATH"
        })
    );
}

#[test]
fn status_order_rows_are_trimmed_and_blanks_dropped() {
    assert_eq!(
        clean_status_order(vec![
            " progress ".into(),
            "".into(),
            "  ".into(),
            "Review".into()
        ]),
        vec!["progress".to_string(), "Review".to_string()]
    );
}

#[test]
fn settings_dto_carries_status_order_and_its_default() {
    let cfg = Config {
        status_order: vec!["review".into()],
        ..Default::default()
    };
    let dto = settings_dto(&cfg, false);
    assert_eq!(dto.status_order, vec!["review".to_string()]);
    assert_eq!(dto.default_status_order, config::default_status_order());
}

#[test]
fn settings_dto_lists_env() {
    let cfg = Config {
        agent_env: BTreeMap::from([("B".into(), "2".into()), ("A".into(), "1".into())]),
        ..Default::default()
    };
    assert_eq!(
        settings_dto(&cfg, false).agent_env,
        vec![ev("A", "1"), ev("B", "2")]
    );
}

fn base_cfg() -> Config {
    Config {
        jira_url: "https://old.example".into(),
        repo_root: Some(PathBuf::from("/r")),
        jira_insecure_tls: false,
        bitbucket_url: String::new(),
        bitbucket_insecure_tls: false,
        status_order: vec!["review".into()],
        agent_env: BTreeMap::from([("A".into(), "1".into())]),
        analysis: Default::default(),
        pipeline: Default::default(),
        days_off: vec![],
    }
}

fn state_with(cfg: Config) -> Arc<AppState> {
    let st = AppState::for_tests(PathBuf::from("/nonexistent"));
    *lock(&st.config) = cfg;
    Arc::new(st)
}

#[tokio::test]
async fn bitbucket_is_saved_once_checked_and_its_token_stays_with_the_address() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::header};
    let server = MockServer::start().await;
    Mock::given(header("Authorization", "Bearer good"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"values": []})))
        .mount(&server)
        .await;
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let st = state_with(base_cfg());
    let saved = Arc::new(Mutex::new(None));
    let connect = async |url: &str, token: &str| {
        let (get, set) = (saved.clone(), saved.clone());
        let (at, asked) = (path.clone(), server_url("", url).unwrap_or_default());
        apply_bitbucket(
            &st,
            path.clone(),
            url,
            token,
            true,
            move || get.lock().unwrap().clone(),
            move |t| {
                // Never with the address of another server.
                let written = config::load_config(&at).bitbucket_url;
                assert!(written.is_empty() || written == asked);
                *set.lock().unwrap() = Some(t.to_string());
                Ok(())
            },
        )
        .await
    };
    assert!(bitbucket(&st).await.unwrap().is_none());
    assert!(connect(&server.uri(), "bad").await.is_err());
    assert!(connect("git.example", "good").await.is_err());
    assert!(!path.exists() && saved.lock().unwrap().is_none());

    connect(&format!(" {}/ ", server.uri()), " good ")
        .await
        .unwrap();
    assert_eq!(saved.lock().unwrap().as_deref(), Some("good"));
    let cfg = config::load_config(&path);
    assert_eq!(cfg.bitbucket_url, server.uri());
    assert!(cfg.bitbucket_insecure_tls);
    assert!(bitbucket(&st).await.unwrap().is_some());

    connect(&server.uri(), "").await.unwrap();
    let other = MockServer::start().await;
    let e = connect(&other.uri(), "").await.unwrap_err();
    assert_eq!(e.message, "Enter a token for this server");
    assert!(other.received_requests().await.unwrap().is_empty());
    assert_eq!(config::load_config(&path).bitbucket_url, server.uri());
    Mock::given(header("Authorization", "Bearer new"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"values": []})))
        .mount(&other)
        .await;
    connect(&other.uri(), "new").await.unwrap();
    assert_eq!(config::load_config(&path).bitbucket_url, other.uri());
}

#[tokio::test]
async fn a_token_that_cannot_be_read_is_told_and_tried_again() {
    let st = state_with(Config {
        bitbucket_url: "https://git.example".into(),
        ..base_cfg()
    });
    assert!(connection(&st, || None).await.is_err());
    // The tab goes on without pull requests.
    assert_eq!(known_site(&st).await.unwrap().base, "https://git.example");
    assert!(
        connection(&st, || Some("t".into()))
            .await
            .unwrap()
            .is_some()
    );
    assert!(connection(&st, || panic!("known")).await.unwrap().is_some());
}

#[tokio::test]
async fn apply_jira_failure_changes_nothing() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let st = state_with(base_cfg());
    let err = apply_jira(
        &st,
        path.clone(),
        "https://jira.example",
        Some("t"),
        false,
        || None,
        |_| async { Err(JiraError::Unauthorized) },
        |_| panic!("token must not be set"),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "auth");
    assert!(!path.exists());
    assert_eq!(*lock(&st.config), base_cfg());
}

#[tokio::test]
async fn apply_jira_success_persists_all() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let got = Arc::new(Mutex::new(None));
    let st = state_with(base_cfg());
    let (p2, got2) = (path.clone(), got.clone());
    apply_jira(
        &st,
        path.clone(),
        " https://jira.example/ ",
        Some(" t "),
        true,
        || None,
        |_| async { Ok(()) },
        move |t| {
            let written = config::load_config(&p2);
            assert_eq!(written.jira_url, "", "never with another address");
            assert_eq!(written.repo_root, base_cfg().repo_root);
            *got2.lock().unwrap() = Some(t.to_string());
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(got.lock().unwrap().as_deref(), Some("t"));
    let cfg = lock(&st.config).clone();
    assert_eq!(cfg.jira_url, "https://jira.example");
    assert!(cfg.jira_insecure_tls);
    let cur = base_cfg();
    assert_eq!(cfg.repo_root, cur.repo_root);
    assert_eq!(cfg.status_order, cur.status_order);
    assert_eq!(cfg.agent_env, cur.agent_env);
    assert_eq!(config::load_config(&path), cfg);
}

#[tokio::test]
async fn apply_jira_keeps_changes_saved_during_the_check() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let st = state_with(base_cfg());
    let st2 = st.clone();
    let p2 = path.clone();
    apply_jira(
        &st,
        path.clone(),
        "https://jira.example",
        Some("t"),
        false,
        || None,
        move |_| async move {
            // Another section saves while the check is in flight.
            let mut g = lock(&st2.config);
            let cfg = update_config(&p2, &g, |c| {
                c.repo_root = Some(PathBuf::from("/new"));
                c.status_order = vec!["done".into()];
                Ok(())
            })
            .unwrap();
            *g = cfg;
            Ok(())
        },
        |_| Ok(()),
    )
    .await
    .unwrap();
    let cfg = lock(&st.config).clone();
    assert_eq!(cfg.jira_url, "https://jira.example");
    assert_eq!(cfg.repo_root, Some(PathBuf::from("/new")));
    assert_eq!(cfg.status_order, vec!["done".to_string()]);
    assert_eq!(config::load_config(&path), cfg);
}

#[tokio::test]
async fn apply_jira_without_a_token_for_the_address_checks_nothing() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    for (url, code) in [
        (base_cfg().jira_url, "not_configured"),
        ("https://jira.example".into(), "auth"),
    ] {
        let moved = code == "auth";
        let err = apply_jira(
            &state_with(base_cfg()),
            path.clone(),
            &url,
            None,
            false,
            move || {
                assert!(!moved, "the saved token is for another address");
                None
            },
            |_| async { panic!("check must not run") },
            |_| panic!("token must not be set"),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code);
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn a_client_is_not_made_of_an_old_address_and_a_new_token() {
    let st = state_with(base_cfg());
    let st2 = st.clone();
    let changed = jira_connection(&st, move || {
        lock(&st2.config).jira_url = "https://new.example".into();
        Some("new".into())
    });
    assert!(changed.await.is_err());
    assert!(st.jira.lock().await.is_none());
    jira_connection(&st, || Some("new".into())).await.unwrap();
    assert!(st.jira.lock().await.is_some());
}

#[tokio::test]
async fn a_failure_while_saving_never_pairs_a_token_with_another_address() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let st = state_with(base_cfg());
    let connect = async |fails: bool| {
        let at = path.clone();
        apply_jira(
            &st,
            path.clone(),
            "https://jira.example",
            Some("t"),
            false,
            || None,
            |_| async { Ok(()) },
            move |_| {
                if fails {
                    return Err("denied".into());
                }
                // The next write finds a folder in its place.
                std::fs::remove_file(&at).unwrap();
                std::fs::create_dir(&at).unwrap();
                Ok(())
            },
        )
        .await
    };
    assert_eq!(connect(true).await.unwrap_err().message, "denied");
    assert_eq!(config::load_config(&path), base_cfg());
    assert_eq!(*lock(&st.config), base_cfg());

    assert!(connect(false).await.is_err());
    assert_eq!(lock(&st.config).jira_url, "");
}

#[tokio::test]
async fn apply_jira_rejects_bad_url() {
    let t = tempfile::tempdir().unwrap();
    let err = apply_jira(
        &state_with(base_cfg()),
        t.path().join("config.toml"),
        "jira.example",
        Some("t"),
        false,
        || None,
        |_| async { Ok(()) },
        |_| Ok(()),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "error");
    assert_eq!(err.message, "Jira URL must start with http:// or https://");
}

#[tokio::test]
async fn concurrent_apply_jira_calls_run_one_after_another() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let st = state_with(base_cfg());
    let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let started = Arc::new(tokio::sync::Notify::new());
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    let a = {
        let (st, path, o1, o2, started) = (
            st.clone(),
            path.clone(),
            order.clone(),
            order.clone(),
            started.clone(),
        );
        tokio::spawn(async move {
            apply_jira(
                &st,
                path,
                "https://a.example",
                Some("ta"),
                false,
                || None,
                move |_| async move {
                    o1.lock().unwrap().push("check a");
                    started.notify_one();
                    wait.await.ok();
                    Ok(())
                },
                move |_| {
                    o2.lock().unwrap().push("token a");
                    Ok(())
                },
            )
            .await
        })
    };
    started.notified().await;
    let b = {
        let (st, path, o1, o2) = (st.clone(), path.clone(), order.clone(), order.clone());
        tokio::spawn(async move {
            apply_jira(
                &st,
                path,
                "https://a.example",
                None,
                true,
                move || {
                    o1.lock().unwrap().push("read token b");
                    Some("ta".into())
                },
                move |_| async move {
                    o2.lock().unwrap().push("check b");
                    Ok(())
                },
                |_| panic!("no new token"),
            )
            .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(*order.lock().unwrap(), ["check a"]);
    release.send(()).unwrap();
    a.await.unwrap().unwrap();
    b.await.unwrap().unwrap();
    assert_eq!(
        *order.lock().unwrap(),
        ["check a", "token a", "read token b", "check b"]
    );
    let cfg = lock(&st.config).clone();
    assert_eq!(cfg.jira_url, "https://a.example");
    assert!(cfg.jira_insecure_tls);
}

#[tokio::test]
async fn apply_jira_caches_the_checked_client() {
    let t = tempfile::tempdir().unwrap();
    let st = state_with(base_cfg());
    let checked = Arc::new(Mutex::new(None));
    let c2 = checked.clone();
    apply_jira(
        &st,
        t.path().join("config.toml"),
        "https://jira.example",
        Some("t"),
        false,
        || None,
        move |c| async move {
            *c2.lock().unwrap() = Some(c);
            Ok(())
        },
        |_| Ok(()),
    )
    .await
    .unwrap();
    let cached = st.jira.lock().await.clone().expect("client cached");
    let checked = checked.lock().unwrap().clone().unwrap();
    assert!(Arc::ptr_eq(&cached, &checked));

    let err = apply_jira(
        &st,
        t.path().join("config.toml"),
        "https://other.example",
        Some("t"),
        false,
        || None,
        |_| async { Err(JiraError::Unauthorized) },
        |_| panic!("token must not be set"),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "auth");
    // The old connection goes on.
    assert!(Arc::ptr_eq(
        &st.jira.lock().await.clone().unwrap(),
        &checked
    ));
}

fn named_repos(root: &Path, names: &[&str]) -> Vec<Repo> {
    names
        .iter()
        .map(|n| {
            std::fs::create_dir_all(root.join(n)).unwrap();
            Repo {
                name: n.to_string(),
                path: root.join(n),
            }
        })
        .collect()
}

#[test]
fn index_repos_runs_only_named_root_repos() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let bin = crate::code_index::tests::fake_binary(&home);
    let repos = named_repos(&t.path().join("root"), &["a", "b", "c"]);
    let mut events = Vec::new();
    index_repos(&bin, &repos, &["c".into(), "zzz".into()], |p| {
        events.push(p)
    });
    let log = std::fs::read_to_string(home.join("indexed.log")).unwrap();
    assert_eq!(log.trim(), t.path().join("root/c").to_string_lossy());
    assert_eq!(
        events,
        vec![CodeIndexProgress {
            repo: "c".into(),
            done: 1,
            total: 1,
            error: None
        }]
    );
}

#[test]
fn index_repos_continues_after_failure() {
    let t = tempfile::tempdir().unwrap();
    let bin = crate::code_index::tests::fake_binary(&t.path().join("home"));
    let repos = named_repos(&t.path().join("root"), &["bad", "b"]);
    let mut events = Vec::new();
    index_repos(&bin, &repos, &["bad".into(), "b".into()], |p| {
        events.push(p)
    });
    let p = |repo: &str, done, error: Option<&str>| CodeIndexProgress {
        repo: repo.into(),
        done,
        total: 2,
        error: error.map(String::from),
    };
    assert_eq!(events, vec![p("bad", 1, Some("boom")), p("b", 2, None)]);
}

#[test]
fn second_index_call_is_rejected_while_busy() {
    let lock = Mutex::new(());
    assert!(!indexing_now(&lock));
    let guard = claim_indexing(&lock).unwrap();
    assert!(indexing_now(&lock));
    let err = claim_indexing(&lock).unwrap_err();
    assert_eq!(err.message, "Indexing is already running");
    drop(guard);
    assert!(!indexing_now(&lock));
    assert!(claim_indexing(&lock).is_ok());
}

#[test]
fn no_repo_root_means_no_repos() {
    assert!(repos_for(&Config::default()).is_empty());
}

#[test]
fn repos_come_from_the_one_root() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("a/.git")).unwrap();
    std::fs::create_dir_all(t.path().join("plain")).unwrap();
    let cfg = Config {
        repo_root: Some(t.path().to_path_buf()),
        ..Default::default()
    };
    let names: Vec<String> = repos_for(&cfg).into_iter().map(|r| r.name).collect();
    assert_eq!(names, vec!["a".to_string()]);
}

#[test]
fn settings_dto_carries_repo_root() {
    assert_eq!(settings_dto(&Config::default(), false).repo_root, None);
    assert_eq!(
        settings_dto(&base_cfg(), false).repo_root.as_deref(),
        Some("/r")
    );
}

#[test]
fn set_field_changes_only_its_field() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let cur = base_cfg();
    let got = update_config(&path, &cur, |c| {
        c.repo_root = Some(PathBuf::from("/x"));
        Ok(())
    })
    .unwrap();
    assert_eq!(got.repo_root, Some(PathBuf::from("/x")));
    assert_eq!(got.agent_env, cur.agent_env);
    assert_eq!(got.status_order, cur.status_order);
    assert_eq!(got.jira_url, cur.jira_url);
    assert_eq!(config::load_config(&path), got);
}

#[test]
fn update_config_without_changes_does_not_write() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let cur = base_cfg();
    let got = update_config(&path, &cur, |c| {
        c.jira_url = cur.jira_url.clone();
        Ok(())
    })
    .unwrap();
    assert_eq!(got, cur);
    assert!(!path.exists());
}

#[tokio::test]
async fn check_saved_writes_nothing() {
    let st = state_with(base_cfg());
    let checked = Arc::new(Mutex::new(None));
    let c2 = checked.clone();
    check_saved(
        &st,
        || Some("t".into()),
        move |c| async move {
            *c2.lock().unwrap() = Some(c);
            Ok(())
        },
    )
    .await
    .unwrap();
    // No config path or Keychain writer is even reachable from here; the
    // shared config stays as it was and the checked client is cached.
    assert_eq!(*lock(&st.config), base_cfg());
    let cached = st.jira.lock().await.clone().expect("client cached");
    assert!(Arc::ptr_eq(
        &cached,
        &checked.lock().unwrap().clone().unwrap()
    ));

    let err = check_saved(
        &st,
        || Some("t".into()),
        |_| async { Err(JiraError::Unauthorized) },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "auth");
    assert_eq!(*lock(&st.config), base_cfg());
    assert!(st.jira.lock().await.is_some(), "failure keeps the cache");
}

#[tokio::test]
async fn check_saved_needs_saved_url_and_token() {
    let st = state_with(Config::default());
    let err = check_saved(
        &st,
        || Some("t".into()),
        |_| async { panic!("must not check") },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "not_configured");

    let st = state_with(base_cfg());
    let err = check_saved(&st, || None, |_| async { panic!("must not check") })
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_configured");
    assert!(st.jira.lock().await.is_none());
}

#[test]
fn update_config_error_does_not_write() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("config.toml");
    let err = update_config(&path, &base_cfg(), |c| {
        c.agent_env = env_map(vec![ev("path", "x")])?;
        Ok(())
    })
    .unwrap_err();
    assert_eq!(err.code, "reserved_var");
    assert_eq!(err.detail.as_deref(), Some("path"));
    assert!(!path.exists());
}
