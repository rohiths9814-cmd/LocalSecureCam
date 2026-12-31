//! LocalSecureCam: a small CCTV recorder (NVR) for a Raspberry Pi.
//!
//!   localsecurecam [--config PATH]               run the recorder and dashboard
//!   localsecurecam hash-password                 make a password hash for the config
//!   localsecurecam check-config [--config PATH]  check the config and show what it does
//!   localsecurecam test-alert [CAMERA] [--config PATH]  send a test alert
//!   localsecurecam security-code [--config PATH] show the code the phone app asks about

mod alerts;
mod auth;
mod camera;
mod config;
mod detect;
mod export;
mod fcm;
mod finder;
mod finisher;
mod health;
mod library;
mod motion;
mod presence;
mod reach;
mod sightings;
mod storage;
mod summary;
mod tamper;
mod tls;
mod tv;
mod web;
mod zones;

use axum::serve::ListenerExt;
use camera::Camera;
use config::Config;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_CONFIG: &str = "/etc/localsecurecam/config.toml";

fn usage() -> ! {
    eprintln!(
        "usage:\n  localsecurecam [--config PATH]\n  localsecurecam hash-password\n  \
         localsecurecam check-config [--config PATH]\n  \
         localsecurecam test-alert [CAMERA] [--config PATH]\n  \
         localsecurecam security-code [--config PATH]\n  \
         localsecurecam find-people PHOTO.jpg [--rotate 90|180|270] [--model PATH]\n\n\
         The config path can also come from LSC_CONFIG (default {DEFAULT_CONFIG})."
    );
    std::process::exit(2);
}

fn hash_password_cli() {
    let pw = rpassword::prompt_password("New password: ").unwrap_or_default();
    let again = rpassword::prompt_password("Same password again: ").unwrap_or_default();
    if pw != again {
        eprintln!("The passwords don't match.");
        std::process::exit(1);
    }
    if pw.chars().count() < 10 {
        eprintln!("Use at least 10 characters.");
        std::process::exit(1);
    }
    match auth::hash_password(&pw) {
        Ok(h) => println!("{h}"),
        Err(e) => {
            eprintln!("Could not hash the password: {e}");
            std::process::exit(1);
        }
    }
}

/// Checks one photo for people and saves a copy with boxes drawn on it.
fn find_people_cli(mut args: impl Iterator<Item = String>) {
    let mut photo = None;
    let mut model = PathBuf::from(config::DEFAULT_PERSON_MODEL);
    let mut turn = 0u16;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--model" => model = args.next().map(PathBuf::from).unwrap_or_else(|| usage()),
            "--rotate" => {
                turn = args
                    .next()
                    .and_then(|d| d.parse().ok())
                    .filter(|d| [0, 90, 180, 270].contains(d))
                    .unwrap_or_else(|| usage())
            }
            p if photo.is_none() && !p.starts_with('-') => photo = Some(PathBuf::from(p)),
            _ => usage(),
        }
    }
    let Some(photo) = photo else { usage() };
    let run = || -> Result<(), String> {
        let jpeg = std::fs::read(&photo).map_err(|e| format!("{}: {e}", photo.display()))?;
        let jpeg = detect::rotate(jpeg, turn)?;
        let d = detect::Detector::load(&model)?;
        let started = std::time::Instant::now();
        let people = d.people(&jpeg, 0.4)?;
        println!(
            "{} people found in {:.2} s",
            people.len(),
            started.elapsed().as_secs_f32()
        );
        for p in &people {
            println!(
                "  {:.0}% sure, at ({:.0}, {:.0})-({:.0}, {:.0})",
                p.score * 100.0,
                p.x0,
                p.y0,
                p.x1,
                p.y1
            );
        }
        if let Some(marked) = detect::mark_people(&jpeg, &people) {
            let out = photo.with_extension("people.jpg");
            std::fs::write(&out, marked).map_err(|e| e.to_string())?;
            println!("Marked copy: {}", out.display());
        }
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

enum Cmd {
    Run,
    CheckConfig,
    TestAlert(Option<String>),
    SecurityCode,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut config_path = std::env::var("LSC_CONFIG")
        .map(PathBuf::from)
        .unwrap_or(DEFAULT_CONFIG.into());
    let mut cmd = Cmd::Run;
    while let Some(a) = args.next() {
        match a.as_str() {
            "hash-password" => {
                hash_password_cli();
                return;
            }
            "find-people" => {
                find_people_cli(args);
                return;
            }
            "check-config" => cmd = Cmd::CheckConfig,
            "test-alert" => cmd = Cmd::TestAlert(None),
            "security-code" => cmd = Cmd::SecurityCode,
            "--config" | "-c" => {
                config_path = args.next().map(PathBuf::from).unwrap_or_else(|| usage())
            }
            "--help" | "-h" => usage(),
            other if matches!(cmd, Cmd::TestAlert(None)) && !other.starts_with('-') => {
                cmd = Cmd::TestAlert(Some(other.to_string()))
            }
            _ => usage(),
        }
    }

    // TLS for alerts uses "ring", which builds quickly on a Pi with no extra
    // tools. rustls marks it deprecated only because it lacks post-quantum key
    // exchange, which doesn't matter for sending alerts.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("LSC_LOG")
                .unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .init();

    if let Cmd::SecurityCode = cmd {
        // Needs no passwords, so it works without the env file loaded.
        match tls::saved_code(&config::state_dir_in(&config_path)) {
            Ok(code) => println!("{code}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let cfg = match Config::load(&config_path) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            tracing::error!("{e}");
            std::process::exit(1);
        }
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2) // plenty for a Pi; ffmpeg does the heavy work
        .enable_all()
        .build()
        .expect("tokio runtime");
    match cmd {
        Cmd::Run => rt.block_on(run(cfg)),
        Cmd::CheckConfig => check_config(&config_path, &cfg),
        Cmd::TestAlert(cam) => rt.block_on(test_alert(cfg, cam)),
        Cmd::SecurityCode => unreachable!("handled above"),
    }
}

fn check_config(path: &std::path::Path, cfg: &Config) {
    println!("{} is valid.\n", path.display());
    println!(
        "Dashboard:   {}://{}{}",
        if cfg.https { "https" } else { "http" },
        cfg.listen,
        if cfg.https { "" } else { " (NOT encrypted)" }
    );
    let mounted = match &cfg.require_mount {
        Some(m) if storage::is_mount_point(m) => format!(" (drive at {} is mounted)", m.display()),
        Some(m) => format!(
            " (drive at {} is NOT mounted: nothing will record)",
            m.display()
        ),
        None => " (no mount check)".into(),
    };
    println!("Recordings:  {}{mounted}", cfg.recordings_dir.display());
    let enc = match storage::encrypted_path(cfg) {
        Some(true) => "yes",
        Some(false) => "no",
        None => "can't tell",
    };
    println!(
        "Drive:       encrypted: {enc}{}",
        if cfg.require_encryption {
            " (required: nothing records unless it's encrypted)"
        } else {
            ""
        }
    );
    println!(
        "Keep:        {} days, and at least {}% free",
        cfg.retention.keep_days, cfg.retention.min_free_percent
    );
    println!("\nCameras:");
    for c in &cfg.cameras {
        let motion = if cfg.motion_on(c) {
            format!("motion {}", cfg.motion_threshold(c))
        } else {
            "motion off".into()
        };
        let keep = c
            .keep_days
            .map(|d| format!(", keep {d} days"))
            .unwrap_or_default();
        let start = match &c.record_hours {
            Some(h) => format!(", records {h}"),
            None if c.autostart => String::new(),
            None => ", starts stopped".into(),
        };
        let audio = if c.audio { ", with sound" } else { "" };
        let turn = if c.person_rotate != 0 {
            format!(", people checked turned {}°", c.person_rotate)
        } else {
            String::new()
        };
        println!(
            "  {:<10} {:<16} {}  ({motion}{keep}{start}{audio}{turn})",
            c.id,
            c.display_name(),
            camera::redact(&c.url)
        );
        if let Some(u) = &c.backup_url {
            println!(
                "  {:<10} small copy for backup from {}{}",
                "",
                camera::redact(u),
                if !cfg.backup.enabled || !c.backup {
                    " (not used: backup is off for this camera)"
                } else {
                    ""
                }
            );
        }
        if let Some(u) = &c.tv_url {
            println!(
                "  {:<10} pictures for the TV page from {}",
                "",
                camera::redact(u)
            );
        }
    }
    let a = &cfg.alerts;
    let mut services = Vec::new();
    if a.telegram.is_some() {
        services.push("Telegram");
    }
    if a.ntfy.is_some() {
        services.push("ntfy");
    }
    if a.fcm.is_some() {
        services.push("the phone app");
    }
    println!(
        "\nAlerts:      {}{}",
        if a.enabled { "on" } else { "off" },
        if services.is_empty() {
            String::new()
        } else {
            format!(", via {}", services.join(" and "))
        }
    );
    if a.enabled {
        let hours = if a.motion_hours.trim().is_empty() {
            "any time".to_string()
        } else {
            a.motion_hours.clone()
        };
        println!(
            "             motion: {} ({hours}), offline: {}, drive: {}",
            if a.on_motion { "yes" } else { "no" },
            if a.on_camera_offline { "yes" } else { "no" },
            if a.on_storage { "yes" } else { "no" },
        );
        println!(
            "             morning summary: {}",
            if a.summary_time.trim().is_empty() {
                "off".to_string()
            } else {
                format!("{} (the app can change it)", a.summary_time.trim())
            }
        );
    }
    let t = &cfg.tamper;
    println!(
        "Tamper:      {}",
        if t.enabled {
            format!(
                "on (learns each camera's views for {} h, then alerts after {} odd checks {} s apart)",
                t.learn_hours, t.after_checks, t.check_every_seconds
            )
        } else {
            "off".to_string()
        }
    );
    let d = &cfg.detection;
    if d.enabled {
        let model_ok = d.model.is_file();
        println!(
            "People:      on ({}, checks every {} s, {:.0}% sure){}",
            if d.hours.trim().is_empty() {
                "any time".to_string()
            } else {
                d.hours.clone()
            },
            d.every_seconds,
            d.min_score * 100.0,
            if model_ok {
                String::new()
            } else {
                format!(
                    "\n             MODEL MISSING: {} (run install.sh again)",
                    d.model.display()
                )
            }
        );
    }
    let h = &cfg.home;
    if !h.phones.is_empty() {
        println!(
            "Home:        alerts pause while {} is on the Wi-Fi (back on {} min after)",
            h.phones.join(" or "),
            h.away_after_minutes
        );
    }
    if let Some(f) = &a.fcm {
        match fcm::Fcm::load(&f.service_account) {
            Ok(k) => println!("App alerts:  Firebase project {}", k.project()),
            Err(e) => println!("App alerts:  NOT WORKING: {e}"),
        }
    }
    let b = &cfg.backup;
    if b.enabled {
        println!(
            "Backup:      to {} ({}, {}, remote kept {} days)",
            b.remote,
            if b.motion_only {
                "clips with motion"
            } else {
                "every clip"
            },
            if b.hours.trim().is_empty() {
                "any time".to_string()
            } else {
                b.hours.clone()
            },
            b.remote_keep_days
        );
        let skipped: Vec<&str> = cfg
            .cameras
            .iter()
            .filter(|c| c.enabled && !c.backup)
            .map(|c| c.id.as_str())
            .collect();
        if !skipped.is_empty() {
            println!("             not backed up: {}", skipped.join(", "));
        }
        if !b.rclone.is_file() {
            println!(
                "             rclone isn't at {}: install it first",
                b.rclone.display()
            );
        }
    } else {
        println!("Backup:      off");
    }
    println!("State:       {}", cfg.state_dir().display());
}

async fn test_alert(cfg: Arc<Config>, camera_id: Option<String>) {
    let alerts = alerts::Alerts::new(cfg.clone(), None);
    let cam = match camera_id {
        Some(id) => match cfg.cameras.iter().find(|c| c.id == id) {
            Some(c) => Some(Camera::new(c.clone(), c.audio)),
            None => {
                eprintln!("No camera with id {id:?} in the config.");
                std::process::exit(1);
            }
        },
        None => None,
    };
    match alerts.test(cam.as_deref()).await {
        Ok(msg) => println!("{msg}."),
        Err((_, e)) => {
            eprintln!("Test alert failed: {e}");
            std::process::exit(1);
        }
    }
}

async fn run(cfg: Arc<Config>) {
    let auth = auth::Auth::with_store(cfg.auth.clone(), cfg.state_dir().join("sessions.json"));
    let alerts = alerts::Alerts::new(cfg.clone(), Some(auth.password_key()));
    let finisher = finisher::Finisher::new(cfg.clone());
    let cameras: Vec<_> = cfg
        .cameras
        .iter()
        .map(|c| {
            let cam = Camera::new(c.clone(), camera::initial_audio(&cfg, c));
            cam.set_zones(camera::initial_zones(&cfg, &c.id));
            cam
        })
        .collect();
    let app = Arc::new(web::App {
        finisher: finisher.clone(),
        exporter: export::Exporter::new(),
        tv: tv::Tv::new(cfg.clone(), &cameras),
        cameras,
        auth,
        cfg: cfg.clone(),
        alerts: alerts.clone(),
        started: std::time::Instant::now(),
    });

    let finder = finder::Finder::new(&cfg);
    finder.apply_saved(&app.cameras);

    let mut workers = Vec::new();
    workers.push(tokio::spawn(
        finder.run(app.cameras.clone(), alerts.clone()),
    ));
    for cam in &app.cameras {
        workers.push(tokio::spawn(camera::run_recorder(cfg.clone(), cam.clone())));
        workers.push(tokio::spawn(camera::run_small_recorder(
            cfg.clone(),
            cam.clone(),
        )));
        workers.push(tokio::spawn(camera::run_motion(
            cfg.clone(),
            cam.clone(),
            alerts.clone(),
        )));
        workers.push(tokio::spawn(reach::run(cam.clone())));
        // Cameras with recording hours follow their schedule instead of autostart.
        if cfg.record_hours(&cam.cfg).is_none() && cam.cfg.autostart {
            cam.start();
        }
    }
    if !alerts.armed() {
        tracing::info!("motion alerts are disarmed");
    }
    if let Some(home) = alerts.presence() {
        workers.push(tokio::spawn(home.run()));
    }
    workers.push(tokio::spawn(run_schedules(
        cfg.clone(),
        app.cameras.clone(),
    )));
    workers.push(tokio::spawn(finisher.run(app.cameras.clone())));
    if cfg.alerts.enabled {
        tracing::info!("alerts on, via {}", alerts.services().join(" and "));
        workers.push(tokio::spawn(alerts.clone().watch(app.cameras.clone())));
        let t = alerts.summary.time();
        if !t.is_empty() {
            tracing::info!("morning summary at {t}");
        }
        workers.push(tokio::spawn(summary::run(app.clone())));
    }
    if cfg.tamper.enabled {
        let tamper = tamper::Tamper::new(&cfg);
        for cam in &app.cameras {
            workers.push(tokio::spawn(tamper.clone().run(
                cfg.clone(),
                cam.clone(),
                alerts.clone(),
            )));
        }
    }

    // Save motion events once they go quiet.
    {
        let app = app.clone();
        tokio::spawn(async move {
            let gap = chrono::Duration::seconds(app.cfg.motion.event_gap_seconds);
            let mut tick = tokio::time::interval(Duration::from_secs(5));
            loop {
                tick.tick().await;
                for c in &app.cameras {
                    c.flush_motion(&app.cfg.recordings_dir, gap, false);
                }
            }
        });
    }

    // Delete old footage on a schedule.
    {
        let cfg = cfg.clone();
        tokio::spawn(async move {
            let every = Duration::from_secs(cfg.retention.cleanup_interval_minutes.max(1) * 60);
            let mut tick = tokio::time::interval(every);
            loop {
                tick.tick().await;
                let cfg = cfg.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    storage::cleanup(&cfg);
                    export::cleanup(&cfg);
                })
                .await;
            }
        });
    }

    let tls = if cfg.https {
        match tls::load_or_make(&cfg.state_dir()) {
            Ok((tls, code)) => {
                tracing::info!("security code for the phone app: {code}");
                Some(tls)
            }
            Err(e) => {
                // Never fall back to plain HTTP without being told to.
                tracing::error!("can't serve HTTPS: {e}");
                std::process::exit(1);
            }
        }
    } else {
        tracing::warn!(
            "https = false: passwords and video go over the network unencrypted. \
             The phone app needs HTTPS"
        );
        None
    };
    let scheme = if tls.is_some() { "https" } else { "http" };
    let listener = match tls::Listener::bind(&cfg.listen, tls).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("can't listen on {}: {e}", cfg.listen);
            std::process::exit(1);
        }
    };
    tracing::info!("dashboard on {scheme}://{}", cfg.listen);

    let server = axum::serve(
        listener.tap_io(|_| {}),
        web::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown({
        let app = app.clone();
        async move {
            shutdown_signal().await;
            app.tv.close();
        }
    });
    if let Err(e) = server.await {
        tracing::error!("web server error: {e}");
    }

    // Stop every camera so ffmpeg closes its files cleanly.
    tracing::info!("shutting down");
    for c in &app.cameras {
        c.stop();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _ = tokio::time::timeout(Duration::from_secs(7), async {
        for c in &app.cameras {
            while c.status() != camera::Status::Stopped {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            c.flush_motion(&cfg.recordings_dir, chrono::Duration::zero(), true);
        }
    })
    .await;
    for w in workers {
        w.abort();
    }
}

/// Starts and stops cameras that have recording hours. It only acts when a
/// window opens or closes, so a manual start or stop in between is kept.
async fn run_schedules(cfg: Arc<Config>, cameras: Vec<Arc<Camera>>) {
    let scheduled: Vec<_> = cameras
        .iter()
        .filter_map(|c| cfg.record_hours(&c.cfg).map(|h| (c.clone(), h)))
        .collect();
    if scheduled.is_empty() {
        return;
    }
    let mut was_inside: Vec<Option<bool>> = vec![None; scheduled.len()];
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    loop {
        tick.tick().await;
        let now = chrono::Local::now().time();
        for (i, (cam, hours)) in scheduled.iter().enumerate() {
            let inside = hours.contains(now);
            if was_inside[i] == Some(inside) {
                continue;
            }
            was_inside[i] = Some(inside);
            if inside {
                tracing::info!("[{}] recording hours started", cam.id());
                cam.start();
            } else {
                tracing::info!("[{}] recording hours ended", cam.id());
                cam.stop();
            }
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = ctrl_c => {},
        _ = term.recv() => {},
    }
}
