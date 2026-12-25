{-# LANGUAGE FlexibleContexts #-}

module Project.Forks (forkTasks, candidateHere, submittedCandidates) where

import Control.Monad.Freer (Eff, Member)
import Data.Text (Text)
import Exomonad.Contrib.Types
  ( Candidate (..), Outcome (..), Task (..), reviewCandidateAtSubmission )
import Project.WorkflowExamples
  ( CandidateAdmissions, CandidateObservation (..), CandidateSettlement (..)
  , admitCandidates )
import Tidepool.Actors.Exomonad
  ( AgentLaunch, CheckpointRefusal, Replies, ResponseResult (..), Workspace (..)
  , atRef, renderGitOid )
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

-- Keep the observation for individual failures. Only a complete batch of new
-- commits matching clean submission checkouts can proceed to diff review.
submittedCandidates :: CandidateObservation -> Maybe [(Task, Candidate)]
submittedCandidates (CandidateObservationFailed _) = Nothing
submittedCandidates (CandidateObservationReady rows) = traverse submitted rows
  where
    submitted (CandidateResponseReceived job _ reply)
      | Produced candidate <- responseValue reply
      , candidateCommit candidate /= taskSource job
      , Right checked <- reviewCandidateAtSubmission candidate (responseWorktree reply)
      = Just (job, checked)
    submitted _ = Nothing
