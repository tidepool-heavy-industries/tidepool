use tidepool_runtime::session::{ModuleEnv, ResidentSession, SessionLib};

/// A real unbootstrapped runtime owner for compiler-free registry controls.
/// Tests issue captures through ResidentSession and drain through the same
/// checkpoint consumer as the actor runner.
pub(crate) struct RuntimeCheckpointFixture {
    pub(crate) id: tidepool_repr::SessionId,
    pub(crate) session: ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>,
    _root: tempfile::TempDir,
}

impl RuntimeCheckpointFixture {
    pub(crate) fn new(id: tidepool_repr::SessionId) -> Self {
        let root = tempfile::tempdir().unwrap();
        let library = SessionLib::open(id, root.path(), ModuleEnv::standalone_default()).unwrap();
        Self {
            id,
            session: ResidentSession::unbootstrapped(
                frunk::HNil,
                tidepool_mcp::CapturedOutput::new(),
                1024,
                Some(library),
            ),
            _root: root,
        }
    }
}
