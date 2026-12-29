use crate::{ble, compass, discovery, display, picture, protocol, rate, ring, settings, simulator};
use anyhow::Result;
use clap::{Parser, Subcommand};
use display::Content;
use std::time::Duration;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Discovery time in seconds
    #[arg(long, default_value_t=10, global=true, value_parser=clap::value_parser!(u64).range(1..=120))]
    scan_seconds: u64,
    /// Session length in seconds, per pace for imu-bench
    #[arg(long, default_value_t=30, global=true, value_parser=clap::value_parser!(u64).range(1..=86400))]
    seconds: u64,
    /// CoreBluetooth IDs from scan for use with multiple pairs
    #[arg(long, global = true, requires = "right")]
    left: Option<String>,
    /// Matching right-arm CoreBluetooth ID from scan
    #[arg(long, global = true, requires = "left")]
    right: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the local simulator. Bluetooth stays off until mirroring is enabled.
    Sim {
        #[arg(long, default_value_t=7820, value_parser=clap::value_parser!(u16).range(1..))]
        port: u16,
    },
    /// Discover nearby G2 arms and R1 rings without connecting
    Scan,
    /// Check both control channels and STREAM availability. Does not open a page or activate audio.
    Check,
    /// Read the saved display height and distance without opening a page
    Height,
    /// Read available battery, firmware and optical settings as JSON
    Status,
    /// Show the magnetic direction reported by the glasses
    Compass,
    /// Show the three live IMU channels and print samples with elapsed seconds
    Imu {
        /// G2 pacing code (100, 200, …, 1000)
        #[arg(long, default_value = "100")]
        pace: rate::Pace,
    },
    /// Compare IMU arrival rates without updating the display on every sample
    ImuBench {
        /// Comma-separated pacing codes. Defaults to all ten.
        #[arg(long, value_delimiter = ',')]
        paces: Vec<rate::Pace>,
    },
    /// Print temple and R1 events while holding a blank native page
    Input,
    /// Show one or more text pages. Tap for the next, double-tap for the previous.
    Text {
        #[arg(required = true)]
        pages: Vec<String>,
        /// Text box left edge in lens pixels
        #[arg(long, default_value_t = 24)]
        x: u32,
        /// Text box top edge in lens pixels
        #[arg(long, default_value_t = 24)]
        y: u32,
    },
    /// Fit a PNG or JPEG onto the display
    Image { path: std::path::PathBuf },
    /// Listen to direct R1 notifications without changing the ring binding
    Ring {
        /// Ring CoreBluetooth ID from scan
        #[arg(long)]
        id: Option<String>,
    },
}

pub async fn run_cli() -> Result<()> {
    let args = Args::parse();
    let content = match &args.command {
        Command::Sim { port } => return simulator::serve(*port, args.left.zip(args.right)),

        Command::Imu { pace } => Some(Content::Motion(*pace)),
        Command::ImuBench { paces } => Some(Content::Benchmark(if paces.is_empty() {
            rate::Pace::all().collect()
        } else {
            paces.clone()
        })),
        Command::Input => Some(Content::Text(
            vec![" ".into()],
            protocol::Position::default(),
        )),
        Command::Text { pages, x, y } => Some(Content::Text(
            {
                anyhow::ensure!(
                    pages
                        .iter()
                        .all(|s| !s.is_empty() && s.len() <= 999 && !s.contains('\0')),
                    "Text must be 1–999 UTF-8 bytes."
                );
                pages.clone()
            },
            protocol::Position::new(*x, *y)?,
        )),
        Command::Image { path } => Some(Content::Image(picture::Picture::load(path)?)),
        _ => None,
    };
    let found = discovery::scan(
        args.scan_seconds,
        args.left.as_deref().zip(args.right.as_deref()),
    )
    .await?;
    let duration = Duration::from_secs(args.seconds);
    match args.command {
        Command::Scan => Ok(()),
        Command::Ring { id } => {
            let p = &discovery::select(&found, discovery::Role::Ring, id.as_deref())?.device;
            let result = tokio::select! {
                interrupted = tokio::signal::ctrl_c() => interrupted.map_err(Into::into),
                res = async {
                    ble::connect(p, "R1").await?;
                    ring::listen(p, duration).await
                } => res,
            };
            ble::disconnect(p).await;
            result
        }
        _ => {
            let [left, right] =
                discovery::pair(&found, args.left.as_deref(), args.right.as_deref())?;
            let result = async {
                let l = ble::Arm::open(&left, "Left arm").await?;
                let r = ble::Arm::open(&right, "Right arm").await?;
                if matches!(args.command, Command::Check) {
                    let info = serde_json::json!({
                        "stream_notify": {
                            "left": l.has_audio_endpoint(),
                            "right": r.has_audio_endpoint()
                        }
                    });
                    println!("{info}");
                } else if matches!(args.command, Command::Compass) {
                    compass::run(l, r, duration).await?;
                } else if matches!(args.command, Command::Height) {
                    settings::read(l, r, true).await?;
                } else if matches!(args.command, Command::Status) {
                    settings::read(l, r, false).await?;
                } else if let Some(content) = content {
                    display::run(l, r, content, duration).await?;
                }
                Ok(())
            }
            .await;
            tokio::join!(ble::disconnect(&left), ble::disconnect(&right));
            result
        }
    }
}
