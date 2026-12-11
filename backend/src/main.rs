//! Entrada CLI — portada incrementalmente (ver `backend/README.md`).
//! Enquanto o port não cobre os comandos, sai com código 2 e mensagem clara
//! em vez de fingir sucesso parcial.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" || args[0] == "help" {
        novidia_backend::cli::show_help(args.get(1).map(|s| s.as_str()));
        return;
    }
    let code = novidia_backend::cli::run(&args);
    std::process::exit(code);
}
