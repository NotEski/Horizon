//! Wasm threads are compiled into Wasmtime for hosts that embed their own engine; the engine every mod runs on has
//! them off. The first test is in the gate and spawns nothing; the second needs threads and is a daily test.
use wasmtime::{Engine, MemoryType, Module, SharedMemory};

const DECLARES_SHARED: &str = r#"(module (memory 1 1 shared))"#;

const IMPORTS_SHARED: &str = r#"(module (import "env" "memory" (memory 1 1 shared)))"#;

const USES_ATOMICS: &str = r#"
(module
  (memory 1 1)
  (func (export "f") (result i32) (i32.atomic.load (i32.const 0))))
"#;

fn chain(e: &wasmtime::Error) -> String {
    format!("{e:?}")
}

#[test]
fn the_mod_engine_refuses_guest_shared_memory_and_atomics() {
    let engine = Engine::new(&crate::runtime::engine_config()).unwrap();

    for (what, text) in [("declares", DECLARES_SHARED), ("imports", IMPORTS_SHARED)] {
        let wasm = wat::parse_str(text).expect("the module parses");
        let err = Module::new(&engine, &wasm)
            .err()
            .unwrap_or_else(|| panic!("a module that {what} a shared memory was accepted"));
        let text = chain(&err);
        assert!(
            text.contains("threads must be enabled for shared memories"),
            "a module that {what} a shared memory was refused for another reason: {text}"
        );
    }

    let wasm = wat::parse_str(USES_ATOMICS).expect("the module parses");
    let err = Module::new(&engine, &wasm).expect_err("a module using an atomic load was accepted");
    let text = chain(&err);
    assert!(
        text.contains("threads support is not enabled"),
        "a module using an atomic load was refused for another reason: {text}"
    );

    let err = SharedMemory::new(&engine, MemoryType::shared(1, 1))
        .expect_err("the mod engine created a shared memory");
    let text = chain(&err);
    assert!(
        text.contains("shared memory support is disabled for this engine"),
        "the host shared memory was refused for another reason: {text}"
    );
}
