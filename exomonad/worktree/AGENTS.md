# Contributor workflow

For this crate's ownership boundaries and invariants, see [CLAUDE.md](CLAUDE.md).

For focused verification, use
`just test //exomonad/worktree:exomonad_worktree_unit_tests --exact FULL_TEST_NAME`.
Exercise retained-checkout, dirty/conflicting-merge, and cleanup failures when
those paths change. These targets require Git and run without GHC.
