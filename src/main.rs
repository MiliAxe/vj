mod calendar;
pub mod camera;
mod cli;
mod completions;
mod config;
mod crypto;
mod engine;
mod entry;
mod fonts;
mod hooks;
mod overlay;
mod profile;
mod server;
mod service;

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser};
use cli::{Cli, Commands, CompletionTarget, ServiceAction};
use config::{get_config_file, Config};
use crypto::GpgAuth;
use entry::{find_entry, load_entries};
use overlay::{OverlayConfig, OverlayStyle};
use std::fs;
use std::process::Command;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = match Config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "Error in configuration file {:?}:\n  {}",
                get_config_file(),
                e
            );
            std::process::exit(1);
        }
    };

    if let Some(cmd) = cli.command {
        match cmd {
            Commands::Record(args) => {
                let encrypt_opt = if args.encrypt {
                    Some(true)
                } else if args.no_encrypt {
                    Some(false)
                } else {
                    None
                };

                let denoise_opt = if args.denoise {
                    Some(true)
                } else if args.no_denoise {
                    Some(false)
                } else {
                    None
                };

                let overlay_opt = if args.overlay {
                    Some(true)
                } else if args.no_overlay {
                    Some(false)
                } else {
                    None
                };

                let overlay_title_opt = if args.overlay_title {
                    Some(true)
                } else if args.no_overlay_title {
                    Some(false)
                } else {
                    None
                };

                let opts = engine::record::RecordOptions {
                    profile: args.profile,
                    encrypt: encrypt_opt,
                    title: args.title,
                    tags: args.tags,
                    note: args.note,
                    interactive: args.interactive,
                    verbose: cli.verbose,
                    wait: args.wait,
                    denoise: denoise_opt,
                    overlay: overlay_opt,
                    overlay_style: args.overlay_style,
                    overlay_font: args.overlay_font,
                    overlay_font_size: args.overlay_font_size,
                    overlay_title: overlay_title_opt,
                    camera: args.camera,
                };
                engine::record::execute_record(opts, &config)?;
            }

            Commands::Import(args) => {
                let encrypt_opt = if args.encrypt {
                    Some(true)
                } else if args.no_encrypt {
                    Some(false)
                } else {
                    None
                };

                let denoise_opt = if args.denoise {
                    Some(true)
                } else if args.no_denoise {
                    Some(false)
                } else {
                    None
                };

                let overlay_opt = if args.overlay {
                    Some(true)
                } else if args.no_overlay {
                    Some(false)
                } else {
                    None
                };

                let overlay_title_opt = if args.overlay_title {
                    Some(true)
                } else if args.no_overlay_title {
                    Some(false)
                } else {
                    None
                };

                let opts = engine::import::ImportOptions {
                    files: args.files,
                    profile: args.profile,
                    encrypt: encrypt_opt,
                    title: args.title,
                    tags: args.tags,
                    note: args.note,
                    interactive: args.interactive,
                    keep: args.keep,
                    verbose: cli.verbose,
                    denoise: denoise_opt,
                    overlay: overlay_opt,
                    overlay_style: args.overlay_style,
                    overlay_font: args.overlay_font,
                    overlay_font_size: args.overlay_font_size,
                    overlay_title: overlay_title_opt,
                };
                engine::import::execute_import(opts, &config)?;
            }

            Commands::InboxServer { port, token } => {
                server::run_inbox_server(port, token, &config).await?;
            }

            Commands::PreviewInbox { file } => {
                engine::import::preview_inbox_item(&file, config.calendar_system())?;
            }

            Commands::Play { entry_id } => {
                engine::play::execute_play(entry_id, cli.verbose, &config)?;
            }

            Commands::Preview { entry_id } => {
                let entries = load_entries(&config.entries_path(), &config.temp_path())?;
                let entry = find_entry(&entries, &entry_id)
                    .with_context(|| format!("Entry not found: {}", entry_id))?;
                let auth = GpgAuth::from_config(&config);
                entry::print_preview(entry, &auth)?;
            }

            Commands::List { quiet } => {
                let entries = load_entries(&config.entries_path(), &config.temp_path())?;
                entry::print_list(&entries, quiet);
            }

            Commands::Random => {
                engine::play::execute_random(cli.verbose, &config)?;
            }

            Commands::Encrypt { target } => {
                let entries = load_entries(&config.entries_path(), &config.temp_path())?;
                let auth = GpgAuth::from_config(&config);

                let targets: Vec<&entry::Entry> = if target == "all" {
                    entries.iter().collect()
                } else {
                    let e = find_entry(&entries, &target)
                        .with_context(|| format!("Entry not found: {}", target))?;
                    vec![e]
                };

                for e in targets {
                    let v_plain = e.dir.join("video.mkv");
                    let note_plain = e.dir.join("note.md");
                    let meta_plain = e.dir.join("meta.json");
                    let thumb_plain = e.dir.join("thumb.jpg");

                    if v_plain.exists() {
                        println!("Encrypting {}...", e.id);
                        crypto::encrypt_file(&v_plain, &auth)?;
                        if note_plain.exists() {
                            let _ = crypto::encrypt_file(&note_plain, &auth);
                        }
                        if thumb_plain.exists() {
                            let _ = crypto::encrypt_file(&thumb_plain, &auth);
                        }
                        if meta_plain.exists() {
                            if let Ok(content) = fs::read_to_string(&meta_plain) {
                                if let Ok(mut meta) = serde_json::from_str::<entry::Meta>(&content)
                                {
                                    meta.encrypted = true;
                                    if let Ok(new_json) = serde_json::to_string_pretty(&meta) {
                                        let _ = fs::write(&meta_plain, new_json);
                                    }
                                }
                            }
                            let _ = crypto::encrypt_file(&meta_plain, &auth);
                        }
                    }
                }
                println!("Encryption complete.");
            }

            Commands::Decrypt { target } => {
                let entries = load_entries(&config.entries_path(), &config.temp_path())?;
                let auth = GpgAuth::from_config(&config);

                let targets: Vec<&entry::Entry> = if target == "all" {
                    entries.iter().collect()
                } else {
                    let e = find_entry(&entries, &target)
                        .with_context(|| format!("Entry not found: {}", target))?;
                    vec![e]
                };

                for e in targets {
                    let v_gpg = e.dir.join("video.mkv.gpg");
                    let note_gpg = e.dir.join("note.md.gpg");
                    let meta_gpg = e.dir.join("meta.json.gpg");
                    let thumb_gpg = e.dir.join("thumb.jpg.gpg");

                    if v_gpg.exists() {
                        println!("Decrypting {}...", e.id);
                        crypto::decrypt_file(&v_gpg, e.dir.join("video.mkv"), &auth)?;
                        if note_gpg.exists() {
                            let _ = crypto::decrypt_file(&note_gpg, e.dir.join("note.md"), &auth);
                        }
                        if thumb_gpg.exists() {
                            let _ =
                                crypto::decrypt_file(&thumb_gpg, e.dir.join("thumb.jpg"), &auth);
                        }
                        if meta_gpg.exists() {
                            let meta_plain = e.dir.join("meta.json");
                            let _ = crypto::decrypt_file(&meta_gpg, &meta_plain, &auth);
                            if let Ok(content) = fs::read_to_string(&meta_plain) {
                                if let Ok(mut meta) = serde_json::from_str::<entry::Meta>(&content)
                                {
                                    meta.encrypted = false;
                                    if let Ok(new_json) = serde_json::to_string_pretty(&meta) {
                                        let _ = fs::write(&meta_plain, new_json);
                                    }
                                }
                            }
                        }
                    }
                }
                println!("Decryption complete.");
            }

            Commands::Delete { entry_ids, force } => {
                entry::execute_delete(
                    entry_ids,
                    force,
                    &config.entries_path(),
                    &config.temp_path(),
                    &config,
                )?;
            }

            Commands::Stats { months, year } => {
                let entries = load_entries(&config.entries_path(), &config.temp_path())?;
                let effective_months = if year {
                    12
                } else {
                    months.unwrap_or(config.stats_months)
                };
                entry::print_stats(
                    &entries,
                    &config.entries_path(),
                    &config.inbox_path(),
                    config.calendar_system(),
                    effective_months,
                );
            }

            Commands::Profiles => {
                println!("vj Compression Profiles:\n");
                println!(
                    "{:<12} {:<18} {:<18} {:<18} {:<16} {:<16}",
                    "PROFILE",
                    "RESOLUTION & FPS",
                    "VIDEO (AV1)",
                    "AUDIO (OPUS)",
                    "EST. (10 MIN)",
                    "EST. (1 HOUR)"
                );
                println!(
                    "{:<12} {:<18} {:<18} {:<18} {:<16} {:<16}",
                    "------------",
                    "------------------",
                    "------------------",
                    "------------------",
                    "----------------",
                    "----------------"
                );

                let builtins = profile::get_builtin_profiles();
                for name in &["potato", "compact", "terry", "balanced", "hq"] {
                    if let Some(p) = builtins.get(*name) {
                        let name_display = if *name == "terry" { "terry (*)" } else { name };
                        println!(
                            "{:<12} {:<18} {:<18} {:<18} {:<16} {:<16}",
                            name_display,
                            format!("{} @ {}fps", p.resolution, p.fps),
                            format!("{} CRF {}", p.vcodec, p.vcrf),
                            format!("{} ({})", p.abitrate, p.acodec),
                            p.est_10m.as_deref().unwrap_or("~"),
                            p.est_1h.as_deref().unwrap_or("~")
                        );
                    }
                }

                if !config.profiles.is_empty() {
                    println!("\nUser-Defined Profiles (from {:?}):", get_config_file());
                    println!(
                        "{:<12} {:<18} {:<18} {:<18} {:<16} {:<16}",
                        "PROFILE",
                        "RESOLUTION & FPS",
                        "VIDEO (AV1)",
                        "AUDIO (OPUS)",
                        "EST. (10 MIN)",
                        "EST. (1 HOUR)"
                    );
                    println!(
                        "{:<12} {:<18} {:<18} {:<18} {:<16} {:<16}",
                        "------------",
                        "------------------",
                        "------------------",
                        "------------------",
                        "----------------",
                        "----------------"
                    );
                    for (name, p) in &config.profiles {
                        println!(
                            "{:<12} {:<18} {:<18} {:<18} {:<16} {:<16}",
                            name,
                            format!("{} @ {}fps", p.resolution, p.fps),
                            format!("{} CRF {}", p.vcodec, p.vcrf),
                            format!("{} ({})", p.abitrate, p.acodec),
                            p.est_10m.as_deref().unwrap_or("Custom"),
                            p.est_1h.as_deref().unwrap_or("Custom")
                        );
                    }
                }

                println!(
                    "\n(*) Default profile. Change with default_profile = \"...\" in {:?}",
                    get_config_file()
                );
            }

            Commands::Fonts => {
                fonts::print_recommended_fonts();
            }

            Commands::Hooks { test } => match test {
                Some(event) => hooks::test_fire(&config, &event)?,
                None => hooks::list_hooks(&config),
            },

            Commands::Config => {
                let config_file = get_config_file();
                if !config_file.exists() {
                    let _ = config.save(&config_file);
                }
                let mut ed = Command::new(&config.editor);
                ed.arg(&config_file);
                let _ = ed.status();
            }

            Commands::Service { action } => match action {
                ServiceAction::Install {
                    port,
                    token,
                    no_enable,
                } => service::install_service(port, token, no_enable, &config)?,
                ServiceAction::Uninstall => service::uninstall_service()?,
                ServiceAction::Start => service::start_service()?,
                ServiceAction::Stop => service::stop_service()?,
                ServiceAction::Restart => service::restart_service()?,
                ServiceAction::Status => service::status_service()?,
                ServiceAction::Logs { follow, lines } => service::logs_service(follow, lines)?,
                ServiceAction::Print { port } => service::print_unit(port, &config),
            },

            Commands::Completions { target } => {
                let mut cmd = Cli::command();
                match target {
                    CompletionTarget::Bash => {
                        completions::print_custom_completion("bash", &mut cmd)
                    }
                    CompletionTarget::Zsh => completions::print_custom_completion("zsh", &mut cmd),
                    CompletionTarget::Fish => {
                        completions::print_custom_completion("fish", &mut cmd)
                    }
                    CompletionTarget::Powershell => {
                        completions::print_custom_completion("powershell", &mut cmd)
                    }
                    CompletionTarget::Elvish => {
                        completions::print_custom_completion("elvish", &mut cmd)
                    }
                    CompletionTarget::Install => completions::install_completions()?,
                }
            }

            Commands::InternalEncode {
                temp_raw,
                entry_dir,
                profile,
                encrypt,
                denoise,
                overlay,
                overlay_style,
                overlay_font,
                overlay_font_size,
                overlay_title,
            } => {
                let (_, profile_spec) = profile::resolve_profile(&profile, &config.profiles)?;
                let style: OverlayStyle = overlay_style
                    .as_deref()
                    .unwrap_or(&config.overlay_style)
                    .parse()
                    .unwrap_or_default();
                let font = overlay_font.unwrap_or_else(|| config.overlay_font.clone());
                let font_size = overlay_font_size.or(config.overlay_font_size);

                let overlay_cfg = OverlayConfig {
                    enabled: overlay,
                    style,
                    font,
                    font_size,
                    show_title: overlay_title,
                };

                let meta_file = entry_dir.join("meta.json");
                let title_opt = if meta_file.exists() {
                    fs::read_to_string(&meta_file)
                        .ok()
                        .and_then(|s| serde_json::from_str::<entry::Meta>(&s).ok())
                        .map(|m| m.title)
                } else {
                    None
                };

                engine::encode::run_encoding(
                    &temp_raw,
                    &entry_dir,
                    &profile_spec,
                    encrypt,
                    &overlay_cfg,
                    title_opt.as_deref(),
                    &config,
                    denoise,
                    false,
                )?;
            }

            Commands::InternalPeek { entry_id } => {
                engine::play::execute_peek(&entry_id, cli.verbose, &config)?;
            }
        }
    } else {
        let mut cmd = Cli::command();
        cmd.print_help()?;
        println!();
    }

    Ok(())
}
