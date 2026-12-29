mod files;
mod fw;
mod host;
mod jobs;
mod serve;
mod setup;
mod space;
mod supervise;
mod sys;

pub fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    let r = match a.as_slice() {
        ["serve"] => sys::runtime().and_then(|rt| rt.block_on(serve::run())),
        ["setup"] => sys::runtime().and_then(|rt| rt.block_on(setup::run())),
        ["host-setup"] => sys::runtime().and_then(|rt| rt.block_on(host::setup())),
        ["host-remove"] => sys::runtime().and_then(|rt| rt.block_on(host::remove())),
        ["host-update"] => sys::runtime().and_then(|rt| rt.block_on(host::update())),
        ["keepalive"] => jobs::keep_alive(),
        ["files", short] => files::run(short),
        ["supervise", short, job] => supervise::run(short, job),
        ["enter", group, uid, tty, rest @ ..] => supervise::enter(group, uid, tty, rest),
        ["version"] => { println!("{}", ps_guest::proto::VERSION); Ok(()) }
        _ => Err(ps_core::types::PsError::BadInput("This program is started by Corevoy only.".into())),
    };
    if let Err(e) = r { eprintln!("ps-guest: {e}"); std::process::exit(1); }
}
