use clap::{Parser, Subcommand};
use oaktree_crypto::{HybridKeypair, HybridPublicKey};
use oaktree_release::build::shipped;
use oaktree_release::{At, Done, ReleaseError, manifest};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "oak-release", version, about = "Build, sign and check a release")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Make a signing key; keep it away from the machine that builds")]
    NewKey { secret: PathBuf, public: PathBuf },
    #[command(about = "Build every program, list its parts and describe both in a manifest")]
    Build {
        out: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    #[command(about = "Sign the manifest of a release")]
    Sign {
        out: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
    #[command(about = "Check the signature and every file of a release")]
    Verify {
        out: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
    #[command(about = "Build it again from the sources, somewhere else, and compare every byte")]
    Reproduce {
        out: PathBuf,
        #[arg(long)]
        key: PathBuf,
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
}

fn public_key(path: &Path) -> Done<HybridPublicKey> {
    Ok(serde_json::from_slice(&fs::read(path).at(path)?)?)
}

fn save_new(path: &Path, bytes: &[u8], mode: u32) -> Done<()> {
    let mut file =
        OpenOptions::new().write(true).create_new(true).mode(mode).open(path).at(path)?;
    file.write_all(bytes).at(path)
}

fn run(command: Command) -> Result<String, ReleaseError> {
    Ok(match command {
        Command::NewKey { secret, public } => {
            let key = HybridKeypair::generate()?;
            save_new(&secret, key.to_hex().as_bytes(), 0o600)?;
            save_new(&public, &serde_json::to_vec_pretty(&key.public_key())?, 0o644)?;
            format!("made {} and {}", secret.display(), public.display())
        }
        Command::Build { out, root } => {
            let made = manifest::make(&root, &root.join("target/release-build"), &out, &shipped())?;
            format!("{} files in {}, from sources {}", made.files.len(), out.display(), made.sources)
        }
        Command::Sign { out, key } => {
            manifest::sign(&out, &HybridKeypair::from_hex(&fs::read_to_string(&key).at(&key)?)?)?;
            format!("signed {}", out.display())
        }
        Command::Verify { out, key } => {
            let signed = manifest::verify(&out, &public_key(&key)?)?;
            format!("{} files are what was signed", signed.files.len())
        }
        Command::Reproduce { out, key, root } => {
            let signed = manifest::verify(&out, &public_key(&key)?)?;
            manifest::reproduce(&root, &signed, &shipped())?;
            "built again somewhere else, every byte is the same".to_string()
        }
    })
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
