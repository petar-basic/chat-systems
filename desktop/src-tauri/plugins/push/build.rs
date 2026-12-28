const COMMANDS: &[&str] = &[
    "register",
    "forget",
    "take_opened",
    "register_listener",
    "remove_listener",
];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .ios_path("ios")
        .build();
}
