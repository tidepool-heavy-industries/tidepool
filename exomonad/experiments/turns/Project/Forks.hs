{-# LANGUAGE FlexibleContexts #-}

module Project.Forks
  ( forkTasks, candidateHere
  , reviewSubmissions, SubmissionReport (..), Submission (..)
  , SubmissionProblem (..), CandidateProblem (..)
  ) where

import Control.Monad.Freer (Eff, Member)
import Data.Either (partitionEithers)
import Data.List.NonEmpty (NonEmpty (..), nonEmpty)
import Data.Text (Text)
import Exomonad.Contrib.Types
  ( Candidate (..), Outcome (..), Task (..), reviewCandidateAtSubmission )
import Project.WorkflowExamples
  ( CandidateAdmissions, CandidateObservation (..), CandidateSettlement (..)
  , admitCandidates )
import Tidepool.Actors.Exomonad
  ( AgentLaunch, AgentRef, AwaitError, CheckpointRefusal, Replies
  , RequestError, ResponseFailure, ResponseResult (..), SpawnError
  , Workspace (..), atRef, renderGitOid )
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

-- | Only a complete batch can proceed to diff review. In a mixed batch the
-- problems and the usable replies each retain their original task order.
data SubmissionReport
  = ObservationFailed AwaitError
  | IncompleteBatch (NonEmpty SubmissionProblem) [Submission]
  | ReadyForReview [Submission]
  deriving (Show)

-- | The original execution and checkout evidence travel with the claim.
data Submission = Submitted Task AgentRef (ResponseResult Candidate)
  deriving (Show)

data SubmissionProblem
  = SpawnFailed Task SpawnError
  | RequestFailed Task AgentRef RequestError
  | ReplyFailed Task AgentRef ResponseFailure
  | WorkerBlocked Task AgentRef (ResponseResult (Text, [Text]))
  | CandidateRejected Submission (NonEmpty CandidateProblem)
  deriving (Show)

data CandidateProblem = StartingCommit | CheckoutRefused Text
  deriving (Eq, Show)

reviewSubmissions :: CandidateObservation -> SubmissionReport
reviewSubmissions (CandidateObservationFailed issue) = ObservationFailed issue
reviewSubmissions (CandidateObservationReady rows) =
  case partitionEithers (map assess rows) of
    ([], accepted) -> ReadyForReview accepted
    (problem : rest, accepted) -> IncompleteBatch (problem :| rest) accepted
  where
    assess (CandidateSpawnNotAdmitted job issue) = Left (SpawnFailed job issue)
    assess (CandidateRequestNotAdmitted job actor issue) = Left (RequestFailed job actor issue)
    assess (CandidateResponseUnavailable job actor issue) = Left (ReplyFailed job actor issue)
    assess (CandidateResponseReceived job actor reply) = case responseValue reply of
      Blocked why evidence -> Left (WorkerBlocked job actor reply { responseValue = (why, evidence) })
      Produced candidate ->
        let submission = Submitted job actor reply { responseValue = candidate }
            checkout = reviewCandidateAtSubmission candidate (responseWorktree reply)
            problems = [StartingCommit | candidateCommit candidate == taskSource job]
                    ++ [CheckoutRefused why | Left why <- [checkout]]
        in maybe (Right submission) (Left . CandidateRejected submission) (nonEmpty problems)
