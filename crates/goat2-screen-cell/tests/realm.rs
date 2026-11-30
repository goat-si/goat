use rquickjs::{Context, Function, Persistent, Runtime};

#[test]
fn private_realm_functions_keep_their_own_intrinsics() {
    let runtime = Runtime::new().unwrap();
    let private = Context::full(&runtime).unwrap();
    let guest = Context::full(&runtime).unwrap();
    let function = private.with(|ctx| {
        let f: Function = ctx.eval("(() => { Object.freeze(Array.prototype); Object.freeze(JSON); return x => JSON.stringify([x].map(y => y)); })()").unwrap();
        Persistent::save(&ctx, f)
    });
    guest.with(|ctx| {
        let f = function.restore(&ctx).unwrap();
        ctx.globals().set("testFn", f).unwrap();
        let out: String = ctx
            .eval("Array.prototype.map = () => ['bad']; JSON.stringify = () => 'bad'; testFn(7)")
            .unwrap();
        assert_eq!(out, "[7]");
    });
}
