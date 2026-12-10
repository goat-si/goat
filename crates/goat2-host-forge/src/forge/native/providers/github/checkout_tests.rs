use super::super::testkit;

#[tokio::test]
async fn recorded_checkout_contracts() {
    for fixture in testkit::fixtures("checkout") {
        testkit::replay(&fixture).await;
    }
}
