#![windows_subsystem = "windows"]

mod catalog;
mod engine;
mod search;
mod ui;
mod windows;

fn main() {
    if let Err(error) = ui::run() {
        windows::alert(std::ptr::null_mut(), &error.to_string());
    }
}

#[cfg(test)]
mod tests;
