//! A host restart on the same port, in a test binary of its own. In the library tests it failed with
//! AddrInUse beside other tests that start children (CI, 2026-12-12): a copy of the dropped listener
//! in such a child, or a sibling test's bind after the drop, holds the port. A restarted host is a
//! new process with neither; this binary starts no child and runs no other test.

use goat2_host_kit::net::bind_exclusive;
use tokio::io::AsyncReadExt;

/// fuck-powershell case tcp-tcb-survives-listener: a host that restarts right after it closed its connections
/// gets its port back. The server side closes first, so its end of the connection still lingers (FIN_WAIT_2 or
/// TIME_WAIT) when the new host binds.
#[tokio::test]
async fn the_port_binds_again_while_the_closed_connection_lingers() {
    let (listener, guard) = bind_exclusive(0).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let (accepted, _) = listener.accept().await.unwrap();
    drop(accepted);
    assert_eq!(
        client.read(&mut [0u8; 1]).await.unwrap(),
        0,
        "server closed first"
    );
    drop((client, listener, guard));
    let (again, _guard) = bind_exclusive(port).expect("the restarted host binds its port");
    assert_eq!(again.local_addr().unwrap().port(), port);
}
