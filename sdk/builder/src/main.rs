fn main() {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let code = ninocut_plugin_builder::cli::run(&args);
    std::process::exit(code);
}
