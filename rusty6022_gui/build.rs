use std::process::Command;

fn main() {
    // The icon of the program file, which Windows shows wherever there is no
    // window to ask: it has to be among the resources of the file. Asked
    // of what is built for: `cfg(windows)` here is of what builds.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("can not put the icon into the program file");
    }

    version();
}

/// `VERSION` for the program: what `git describe` says of the source, or
/// the version of the package where there is no git or no repository.
fn version() {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };

    let version = git(&["describe", "--tags", "--always", "--dirty"])
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=VERSION={version}");

    // Described again after a commit, a checkout, a tag, or a change to the
    // sources, which may make it dirty. --git-path finds the files in a
    // worktree too.
    for path in ["HEAD", "index", "refs/tags", "packed-refs"] {
        if let Some(path) = git(&["rev-parse", "--git-path", path]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=../rusty6022_lib/src");
    println!("cargo:rerun-if-changed=build.rs");
}
