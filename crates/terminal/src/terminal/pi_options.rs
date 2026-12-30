//! Literal settings for Pi launches that retain the native PTY owner.

use guild_session::{HarnessKind, Settings, harness::LaunchSelection};

pub struct LaunchOptions {
    pub environment: Vec<(String, String)>,
    arguments: Vec<String>,
}

impl LaunchOptions {
    pub fn configured(settings: &Settings) -> Result<Self, String> {
        Self::parse(
            settings.launch_prefixes.get(HarnessKind::Pi),
            settings.launch_arguments.get(HarnessKind::Pi),
        )
    }

    pub fn parse(prefix: &str, arguments: &str) -> Result<Self, String> {
        Ok(Self {
            environment: environment(prefix)?,
            arguments: native_arguments(arguments)?,
        })
    }

    /// Workflow choices are frozen in the session record. An explicit workflow
    /// model also takes precedence over the Settings provider, which Pi would
    /// otherwise use when resolving that model.
    pub fn arguments_for(self, selection: Option<&LaunchSelection>) -> Vec<String> {
        self.arguments
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|pair| {
                !selection.is_some_and(|selection| match pair[0].as_str() {
                    "--model" | "--provider" => selection.model.is_some(),
                    "--thinking" => selection.effort.is_some(),
                    _ => false,
                })
            })
            .flatten()
            .cloned()
            .collect()
    }
}

pub fn environment(prefix: &str) -> Result<Vec<(String, String)>, String> {
    const SYNTAX: &str = "Use env NAME=value with literal assignments for the Pi launch prefix.";
    let words = shell_words::split(prefix).map_err(|_| SYNTAX)?;
    let Some((command, assignments)) = words.split_first() else {
        return if prefix.trim().is_empty() {
            Ok(Vec::new())
        } else {
            Err(SYNTAX.into())
        };
    };
    if command != "env" || assignments.is_empty() {
        return Err(SYNTAX.into());
    }
    assignments
        .iter()
        .map(|assignment| {
            let (name, value) = assignment.split_once('=').ok_or(SYNTAX)?;
            let mut letters = name.bytes();
            if !letters
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                || !letters.all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || value.contains('\0')
            {
                return Err(SYNTAX.to_owned());
            }
            if protected_environment(name) {
                return Err(format!(
                    "Pi launch prefix cannot set reserved variable {name}."
                ));
            }
            Ok((name.to_owned(), value.to_owned()))
        })
        .collect()
}

fn protected_environment(name: &str) -> bool {
    ["GUILD_", "NODE_", "DYLD_", "LD_"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || guild_session::network::PROXY_KEYS.contains(&name)
        || matches!(
            name,
            "PATH"
                | "HOME"
                | "XDG_CONFIG_HOME"
                | "XDG_DATA_HOME"
                | "PI_CODING_AGENT_DIR"
                | "PI_CODING_AGENT_SESSION_DIR"
                | "PI_MANAGED_INSTALL_ROOT"
                | "PI_PACKAGE_DIR"
                | "PI_SELF_UPDATE_COMMAND"
                | "PI_SESSION_FILE"
                | "PI_SESSION_ID"
                | "PI_PROGRAM_STATUS"
                | "OSC7577_TOKEN"
        )
}

fn native_arguments(arguments: &str) -> Result<Vec<String>, String> {
    let args = shell_words::split(arguments).map_err(|_| PI_ARGUMENT_SYNTAX)?;
    validate_arguments(&args)?;
    Ok(args)
}

const PI_ARGUMENT_SYNTAX: &str =
    "Pi launch arguments accept --model, --provider, --models and --thinking with separate values.";

pub fn validate_arguments(args: &[String]) -> Result<(), String> {
    const SYNTAX: &str = PI_ARGUMENT_SYNTAX;
    let (pairs, remainder) = args.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(SYNTAX.into());
    }
    let mut provider = false;
    let mut model = false;
    for pair in pairs {
        let option = pair[0].as_str();
        let value = pair[1].as_str();
        if value.trim().is_empty() || value.starts_with('-') || value.chars().any(char::is_control)
        {
            return Err(SYNTAX.into());
        }
        match option {
            "--provider" => provider = true,
            "--model" => model = true,
            "--models" if value.split(',').all(|part| !part.trim().is_empty()) => {}
            "--thinking"
                if matches!(
                    value,
                    "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                ) => {}
            _ => return Err(SYNTAX.into()),
        }
    }
    if provider && !model {
        return Err("Pi launch arguments require --model when setting --provider.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_environment_values_stay_literal_and_cannot_change_launch_ownership_or_routing() {
        let options =
            LaunchOptions::parse("env EXAMPLE='a $HOME & café' EMPTY= EQUALS=a=b", "").unwrap();
        assert_eq!(
            options.environment,
            [
                ("EXAMPLE".into(), "a $HOME & café".into()),
                ("EMPTY".into(), "".into()),
                ("EQUALS".into(), "a=b".into())
            ]
        );
        for prefix in [
            "env",
            "env EXAMPLE=1 command",
            "env PATH=/other/bin",
            "env HOME=/other/home",
            "env XDG_DATA_HOME=/other/data",
            "env GUILD_RUNTIME=foreign",
            "env NODE_OPTIONS=preload",
            "env DYLD_INSERT_LIBRARIES=preload",
            "env LD_PRELOAD=preload",
            "env PI_CODING_AGENT_SESSION_DIR=elsewhere",
            "env PI_SESSION_FILE=elsewhere",
            "env no_proxy=localhost",
            "env HTTP_PROXY=elsewhere",
            "env 1_KEY=invalid",
            "env -i KEY=value",
            "proxy-command",
        ] {
            assert!(LaunchOptions::parse(prefix, "").is_err(), "{prefix}");
        }
    }

    #[test]
    fn pi_arguments_cannot_supply_another_mode_storage_or_startup_input() {
        for arguments in [
            "--session /tmp/another.jsonl",
            "--no-session",
            "-r",
            "--",
            "--mode=rpc",
            "install",
            "@attachment",
            "--version",
            "--model",
            "--provider fixture",
            "--model --print",
            "--model fixture unrelated",
            "--thinking custom",
            "--models fixture,",
        ] {
            assert!(LaunchOptions::parse("", arguments).is_err(), "{arguments}");
        }
        assert!(LaunchOptions::parse(
            "",
            "--provider fixture --model 'pattern with spaces' --models 'fixture/*,local/*' --thinking high",
        ).is_ok());
    }

    #[test]
    fn explicit_workflow_choices_override_only_the_matching_pi_defaults() {
        let settings = "--provider default --model default --models 'fixture/*' --thinking low";
        let pinned = LaunchSelection {
            model: Some("fixture/model".into()),
            effort: None,
        };
        let options = LaunchOptions::parse("", settings).unwrap();
        assert_eq!(
            options.arguments_for(Some(&pinned)),
            ["--models", "fixture/*", "--thinking", "low"]
        );
        let pinned = LaunchSelection {
            model: None,
            effort: Some("high".into()),
        };
        let options = LaunchOptions::parse("", settings).unwrap();
        assert_eq!(
            options.arguments_for(Some(&pinned)),
            [
                "--provider",
                "default",
                "--model",
                "default",
                "--models",
                "fixture/*"
            ]
        );
    }
}
