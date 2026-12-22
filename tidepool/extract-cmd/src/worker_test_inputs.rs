//! The Buck source walk follows includes even inside inline test modules.
//! This registered test file keeps worker changes out of production Rust inputs.

pub(super) const EXTRACT_REQUEST_SOURCE: &str =
    include_str!("../../../bridge/haskell/src/Tidepool/ExtractRequest.hs");
pub(super) const WORKER_SERVER_SOURCE: &str =
    include_str!("../../../bridge/haskell/src/Tidepool/WorkerServer.hs");
pub(super) const PRODUCER_SHAPE_LOG: &str =
    include_str!("../../../bridge/haskell/test-cell-splitter/fixtures/logging/producer-shape.txt");
