use tidepool_codegen::suspension::RealmId;
use tidepool_runtime::session::{ResidentHole, ResidentSession};

fn run(
    session: &mut ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>,
    hole: &ResidentHole,
    site: i64,
    realm: RealmId,
) {
    let entry = session
        .capture_request_receiver_entry(hole, site, realm)
        .unwrap();
    session.run_request_receiver_entry(entry).unwrap();
}

fn main() {}
