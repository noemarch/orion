//! Compile-level check that the gpui-kit 1.0.0 direct dependencies resolve
//! against the pinned sources: each name below is referenced only as a type,
//! so this test proves the type exists without constructing it.

#[test]
fn gpui_kit_v1_direct_deps_resolve() {
    let _global_state = std::any::type_name::<gpui_base::GlobalState>();
    let _size = std::any::type_name::<gpui_component::Size>();
    let _host_value = std::any::type_name::<gpui_shell::HostValue>();
    let _app = std::any::type_name::<gpui_kit::App>();
}
