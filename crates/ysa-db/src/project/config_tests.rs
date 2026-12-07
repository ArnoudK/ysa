use super::{create_checkout_directory, git_dependency_checkout, git_output};
use std::{error::Error, fs, path::Path, process::Command};

#[test]
fn git_dependency_urls_cannot_supply_options_or_external_commands() -> Result<(), Box<dyn Error>> {
    let directory = create_checkout_directory(&std::env::temp_dir())?;
    for url in ["--upload-pack=command", "ext::command", "EXT::command"] {
        let result = git_dependency_checkout(&directory, "remote", url, &"0".repeat(40));
        assert!(result.is_err());
        assert!(
            !directory.join(".ysa").exists(),
            "URL must be rejected before creating a checkout"
        );
    }
    fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn failed_git_checkouts_leave_no_cached_or_partial_dependency() -> Result<(), Box<dyn Error>> {
    let directory = create_checkout_directory(&std::env::temp_dir())?;
    let repository = directory.join("remote");
    fs::create_dir(&repository)?;
    git(&repository, &["init", "--quiet", "--initial-branch=main"])?;
    git(
        &repository,
        &[
            "-c",
            "user.name=YSA test",
            "-c",
            "user.email=ysa@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "--message=initial",
        ],
    )?;
    let remote = repository.to_str().ok_or("test path is not UTF-8")?;
    let invalid = "0".repeat(40);
    for _ in 0..2 {
        assert!(git_dependency_checkout(&directory, "remote", remote, &invalid).is_err());
        assert_eq!(
            fs::read_dir(directory.join(".ysa/dependencies"))?.count(),
            0
        );
    }
    let commit = git_output(&repository, ["rev-parse", "HEAD"])?;
    let checkout = git_dependency_checkout(&directory, "remote", remote, &commit)?;
    assert_eq!(git_output(&checkout, ["rev-parse", "HEAD"])?, commit);
    assert_eq!(
        git_dependency_checkout(&directory, "remote", remote, &commit)?,
        checkout
    );
    assert_eq!(
        fs::read_dir(directory.join(".ysa/dependencies"))?.count(),
        1
    );
    fs::remove_dir_all(directory)?;
    Ok(())
}

fn git(directory: &Path, args: &[&str]) -> Result<(), Box<dyn Error>> {
    let output = Command::new("git")
        .current_dir(directory)
        .args(args)
        .env("GIT_AUTHOR_DATE", "2000-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2000-01-01T00:00:00Z")
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "Git test setup failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(())
}
