fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(result) = guild_desktop::update::helper::entry(&args) {
        return result.map_err(|error| anyhow::anyhow!("fixture update helper: {error:?}"));
    }
    let menu = args.len() == 1 && args[0] == "--guild-open";
    anyhow::ensure!(
        args.is_empty() || menu,
        "fixture accepts no public commands"
    );
    guild_desktop::native_preview::session_server::run(menu)
}
