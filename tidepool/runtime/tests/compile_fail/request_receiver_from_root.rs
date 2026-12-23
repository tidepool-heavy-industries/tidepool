use tidepool_runtime::session::{ResidentSession, RootCustody};

fn run(
    session: &mut ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>,
    root: RootCustody,
) {
    session.run_request_receiver_entry(root).unwrap();
}

fn main() {}
