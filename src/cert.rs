use anyhow::{Context, Result};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;

/// OpenSSL config describing the C2PA-compatible X.509v3 extensions. Resolved at
/// compile time so generation does not depend on the process working directory.
pub const OPENSSL_CONFIG: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/config/c2pa_dsc_unified.cnf");

pub struct CertPaths {
    pub dir: PathBuf,
    pub ca_cert: PathBuf,
    pub private_key: PathBuf,
    pub cert: PathBuf,
}

impl CertPaths {
    pub fn provider(certs_dir: &Path) -> Self {
        Self::new(certs_dir, "provider")
    }

    fn new(certs_dir: &Path, name: &str) -> Self {
        Self {
            dir: certs_dir.to_path_buf(),
            ca_cert: certs_dir.join("ca.crt"),
            private_key: certs_dir.join(format!("{name}.key")),
            cert: certs_dir.join(format!("{name}.crt")),
        }
    }
}

fn run_openssl(args: &[&str]) -> Result<()> {
    let output = Command::new("openssl")
        .args(args)
        .output()
        .context("failed to run openssl")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("openssl failed: {}", stderr);
    }
    Ok(())
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn require_readable_key(certs: &CertPaths) -> Result<()> {
    File::open(&certs.private_key).with_context(|| {
        format!(
            "certificate files exist in {} but {} is not readable; \
             check ownership/permissions, or remove the files and re-run",
            certs.dir.display(),
            certs.private_key.display()
        )
    })?;
    Ok(())
}

fn require_openssl_config(openssl_config: &Path) -> Result<()> {
    if openssl_config.exists() {
        return Ok(());
    }
    anyhow::bail!(
        "OpenSSL config not found at {}. \
         Required for C2PA-compatible cert generation.",
        openssl_config.display()
    )
}

fn ensure_provider_certs(certs: &CertPaths, openssl_config: &Path) -> Result<()> {
    let present = [
        certs.ca_cert.exists(),
        certs.private_key.exists(),
        certs.cert.exists(),
    ];
    if present.iter().all(|p| *p) {
        require_readable_key(certs)?;
        return Ok(());
    }

    // Never overwrite existing files: a partly populated directory (including
    // leftovers like ca.key/ca.srl from an interrupted run) needs cleanup or a
    // D-Trust delivery. An empty or missing directory is safe to generate into.
    if certs.dir.exists()
        && std::fs::read_dir(&certs.dir)
            .with_context(|| format!("failed to read {}", certs.dir.display()))?
            .next()
            .is_some()
    {
        anyhow::bail!(
            "{} is partly populated: ca.crt present={}, provider.crt present={}, \
             provider.key present={}. Remove the directory and re-run to regenerate, \
             or add the missing files (utils/prepare-dtrust-certs.sh for a real delivery).",
            certs.dir.display(),
            present[0],
            present[2],
            present[1]
        );
    }

    require_openssl_config(openssl_config)?;
    std::fs::create_dir_all(&certs.dir)
        .with_context(|| format!("failed to create {}", certs.dir.display()))?;

    println!("Generating C2PA-compatible provider certificates...");
    generate_ca(certs, openssl_config)?;
    generate_provider_identity(certs, openssl_config)?;
    println!("Certificates generated successfully.");
    Ok(())
}

fn generate_ca(certs: &CertPaths, openssl_config: &Path) -> Result<()> {
    let ca_key = path_str(&certs.dir.join("ca.key"));
    let ca_cert = path_str(&certs.ca_cert);
    let config = path_str(openssl_config);

    run_openssl(&[
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-keyout",
        &ca_key,
        "-out",
        &ca_cert,
        "-days",
        "3650",
        "-extensions",
        "v3_ca",
        "-config",
        &config,
        "-subj",
        "/C=ES/O=Fluendo S.A./CN=Fluendo DSC Root CA",
    ])?;
    println!(
        "  -> Generated {ca_key}: CA private key; signs the provider certificate. Anyone with this key can create certificates players will trust, so keep it secret"
    );
    println!(
        "  -> Generated {ca_cert}: CA certificate; contains the CA public key. It's the trust anchor — players trust any certificate that chains back to it"
    );
    Ok(())
}

fn generate_provider_identity(certs: &CertPaths, openssl_config: &Path) -> Result<()> {
    let key = path_str(&certs.private_key);
    let cert = path_str(&certs.cert);
    let ca_key = path_str(&certs.dir.join("ca.key"));
    let ca_cert = path_str(&certs.ca_cert);
    let csr = path_str(&certs.private_key.with_extension("csr"));
    let config = path_str(openssl_config);

    run_openssl(&[
        "req",
        "-new",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-keyout",
        &key,
        "-out",
        &csr,
        "-extensions",
        "v3_req",
        "-config",
        &config,
        "-subj",
        "/C=ES/O=Fluendo S.A./CN=Fluendo DSC Signer",
    ])?;
    println!("  -> Generated {key}: Signer private key; signs the media stream's content hashes");

    run_openssl(&[
        "x509",
        "-req",
        "-in",
        &csr,
        "-CA",
        &ca_cert,
        "-CAkey",
        &ca_key,
        "-CAcreateserial",
        "-out",
        &cert,
        "-days",
        "365",
        "-extensions",
        "v3_end_entity",
        "-extfile",
        &config,
    ])?;
    let _ = std::fs::remove_file(&csr);
    println!(
        "  -> Generated {cert}: Signer certificate; contains the signer's public key and is signed by the CA, so players can verify the signature and trace it to the trusted CA"
    );
    let ca_serial = path_str(&certs.dir.join("ca.srl"));
    println!(
        "  -> Generated {ca_serial}: CA serial counter; openssl uses it so every issued certificate gets a unique serial number"
    );
    Ok(())
}

/// Materialise (or validate) the provider identity in `certs_dir`.
/// Existing files are never overwritten.
pub fn prepare(certs_dir: &Path) -> Result<CertPaths> {
    let provider = CertPaths::provider(certs_dir);
    ensure_provider_certs(&provider, Path::new(OPENSSL_CONFIG))?;
    Ok(provider)
}
