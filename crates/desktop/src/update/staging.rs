//! Build instructions for an acknowledged Local directory. Resolve aliases off the UI thread.
use std::{
    fs,
    path::{Component, Path},
};

pub(crate) fn command(directory: &Path, running: Option<&Path>) -> Option<String> {
    let path = directory.to_str()?;
    if !directory.is_absolute()
        || path.chars().any(char::is_control)
        || directory
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return None;
    }
    let ancestor = guild_session::update::bundle::staging_ancestor(directory).ok()??;
    if !ancestor.is_dir() {
        return None;
    }
    let target = directory.join("Guild.app");
    let existing = match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_dir() => Some(target.canonicalize().ok()?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        _ => return None,
    };
    if let Some(app) = running {
        let app = app.canonicalize().ok()?;
        if contains_directory(&ancestor, &app)? {
            return None;
        }
        if let Some(target) = existing
            && contains_directory(&app, &target)?
        {
            return None;
        }
    }
    Some(format!(
        "just build-stage '{}'",
        path.replace('\'', "'\\''")
    ))
}

// A volume alias can give the same directory two canonical spellings.
fn contains_directory(path: &Path, directory: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let expected = directory.metadata().ok()?;
    for ancestor in path.ancestors() {
        let actual = ancestor.metadata().ok()?;
        if (actual.dev(), actual.ino()) == (expected.dev(), expected.ino()) {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    #[test]
    fn commands_cannot_target_or_enter_the_running_bundle_through_an_alias() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let app = root.join("Guild.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&app, &alias).unwrap();
        let parent = root.join("parent");
        std::os::unix::fs::symlink(root, &parent).unwrap();
        let dangling = root.join("pending");
        std::os::unix::fs::symlink(app.join("future"), &dangling).unwrap();
        for dir in [
            dangling.join("stage"),
            root.to_owned(),
            app.clone(),
            alias.join("Contents/missing"),
            parent,
            root.join("Applications/path"),
        ] {
            assert_eq!(super::command(&dir, Some(&app)), None);
        }
        assert!(super::command(&root.join("separate stage"), Some(&app)).is_some());
        assert!(!root.join("separate stage").exists());
    }

    #[test]
    fn both_stage_recipes_pass_one_literal_destination_even_with_another_home() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let source = include_str!("../../../../justfile");
        fs::write(
            root.join("justfile"),
            format!(
                "set allow-duplicate-recipes\n{source}\ncheck:\n    @true\nbundle:\n    @true\n"
            ),
        )
        .unwrap();
        let bin = root.join("target/release/guild-release");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "#!/bin/sh\n[ \"$#\" = 3 ] && [ \"$1\" = stage ] && [ \"$2\" = target/release/Guild.app ] || exit 2\nprintf %s \"$3\" > received\n").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        for name in [
            "новая папка",
            "literal $HOME $(touch unexpected) `touch unexpected`",
            "a'b\"; & | \\z",
        ] {
            let destination = root.join(name);
            let command = super::command(&destination, None).unwrap();
            let output = Command::new("/bin/sh")
                .current_dir(root)
                .env("HOME", root.join("other"))
                .args(["-c", &command])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(!root.join("unexpected").exists());
            assert_eq!(
                fs::read(root.join("received")).unwrap(),
                destination.as_os_str().as_encoded_bytes()
            );
        }
        let state = root.join("other state");
        assert!(
            Command::new("just")
                .current_dir(root)
                .env("GUILD_STATE_DIR", &state)
                .arg("build-stage")
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            fs::read(root.join("received")).unwrap(),
            state.join("update").as_os_str().as_encoded_bytes()
        );
    }
}
