{-# LANGUAGE FlexibleContexts #-}

module Project.Forks (forkTasks, candidateHere) where

import Control.Monad.Freer (Eff, Member)
import Data.Text (Text)
import Exomonad.Contrib.Types (Candidate (..), Task (..))
import Project.WorkflowExamples (CandidateAdmissions, admitCandidates)
import Tidepool.Actors.Exomonad
  ( AgentLaunch, CheckpointRefusal, Replies, Workspace (..), atRef, renderGitOid )
import Tidepool.Actors.Worktree (boundWorktree, worktreeHead)
import Tidepool.Effects.Core (BoundWorktree, GitRef (..), WorktreeError)
import Tidepool.Model (ForkAgent, KnownFamily, Model)

-- A task already names its starting commit. Use that same fact for the
-- checkout and the assignment, including when tasks start at different tips.
forkTasks
  :: (KnownFamily modelFamily, Member (ForkAgent modelFamily) effects,
      Member AgentLaunch effects, Member Replies effects)
  => Model modelFamily -> [Task] -> Eff effects (Either CheckpointRefusal CandidateAdmissions)
forkTasks model = admitCandidates model . map atSource
  where
    atSource job = (ForkWorktree (atRef (GitRef (renderGitOid (taskSource job)))), job)

-- The worker supplies the checks. Its checkout supplies the commit. The lead
-- still compares that claim with the independent observation at reply time.
candidateHere
  :: Member BoundWorktree effects
  => [Text] -> [Text] -> Eff effects (Either WorktreeError Candidate)
candidateHere checked remaining = do
  tip <- boundWorktree >>= either (pure . Left) worktreeHead
  pure ((\oid -> Candidate oid checked remaining) <$> tip)
