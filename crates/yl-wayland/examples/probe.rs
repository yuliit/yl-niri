//! 调试用的小例子：连上当前合成器，把所有全局对象打一行。
//!
//! 排查「某个协议合成器到底给不给」时最省事的办法，只依赖 `wayland-client`，
//! 不走本 crate 的 [`yl_wayland::App`]——问题如果出在 App 里，这里还能拿到
//! 干净的对照结果。

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

fn main() {
    let conn = Connection::connect_to_env().unwrap();
    let (globals, _queue) = registry_queue_init::<State>(&conn).unwrap();
    for global in globals.contents().clone_list() {
        println!("{} v{} {}", global.interface, global.version, global.name);
    }
}
