// window setup, main loop
mod vec2;
mod config;
mod sim;
mod render;
mod application;
mod input;
mod selection;
mod ui;
mod menu;

use vec2::*;
pub fn main(){
    application::Application::new().run();
}