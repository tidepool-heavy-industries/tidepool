{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}

module Project.ForkChecks (mixed) where

import Control.Monad (replicateM, void)
import Control.Monad.Freer (Eff, Member)
import qualified Data.Text as T
import Tidepool.Check

-- Use the same import and split across notebook items as an interactive lead.
mixed :: Member RecipeCheck effects => Eff effects ()
mixed = do
  lead <- root
  base <- git lead ["rev-parse", "HEAD"]
  void $ turn lead $ T.unlines
    [ "import Project.Forks"
    , "let base = " <> gitOidLiteral base
    , "let job name = task name name [name] \"submit a clean commit\""
    , "let unavailable = " <> gitOidLiteral (T.replicate (T.length base) "0")
    , "Right batch <- forkTasks currentModel [job \"first\" base, job \"missing\" unavailable, job \"cancel\" base, job \"last\" base]"
    ]
  assertCell lead "independent admissions" $ T.unlines
    [ "case (candidateCheckpointRelease batch, candidateAdmissions batch) of"
    , "  (Right (), [CandidateRequested {}, CandidateSpawnRefused {}, CandidateRequested {}, CandidateRequested {}]) -> True"
    , "  _ -> False"
    ]
  -- Admission results follow the task list. Workers can wake in any order.
  workers <- replicateM 3 activation
  let labels = map checkLabel workers
      worker name = case [checkActor w | w <- workers, checkLabel w == name] of
        [actor] -> actor
        _ -> error ("expected one worker named " ++ T.unpack name ++ " in " ++ show labels)
  check ("only admitted tasks activated, got " <> T.pack (show labels))
    (all (`elem` labels) ["first", "cancel", "last"])
  void $ turn lead "let [_,_,CandidateRequested _ worker _ _,_] = candidateAdmissions batch\n_ <- stopAgent worker"
  void $ turn (worker "last") "respond (Blocked \"Need a decision\" [] :: Outcome Candidate)"
  tip <- checkpoint (worker "first") "first" "new contents\n" "first candidate"
  void $ turn (worker "first") $ T.unlines
    [ "import Project.Forks"
    , "Right result <- candidateHere [\"local\"] [\"joined\"]"
    , "respond (Produced result)"
    ]
  void $ turn lead "observed <- awaitCandidates (candidateAdmissions batch)"
  assertCell lead "the successful submission survives a refusal, cancellation and blocker" $ T.unlines
    [ "case observed of"
    , "  CandidateObservationReady [CandidateResponseReceived _ _ ok, CandidateSpawnNotAdmitted {}, CandidateResponseUnavailable {}, CandidateResponseReceived _ _ issue] -> case (responseValue ok, responseValue issue) of"
    , "    (Produced candidate, Blocked \"Need a decision\" []) -> candidate == Candidate " <> gitOidLiteral tip <> " [\"local\"] [\"joined\"] && reviewCandidateAtSubmission candidate (responseWorktree ok) == Right candidate"
    , "    _ -> False"
    , "  _ -> False"
    ]
  unchanged <- git lead ["rev-parse", "HEAD"]
  check "the candidate belongs to its own checkout" (unchanged == base && tip /= base)
