fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = std::panic::catch_unwind(|| toolbox_statusline::run_cli(&args)).unwrap_or(0);
    std::process::exit(code);
}
