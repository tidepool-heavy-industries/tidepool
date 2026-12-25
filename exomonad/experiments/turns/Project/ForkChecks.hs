{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}

module Project.ForkChecks (mixed, joined) where

import Control.Monad (forM, replicateM, void)
import Control.Monad.Freer (Eff, Member)
import qualified Data.Text as T
import Tidepool.Check

-- A submission is a proposal to review. Traverse all settlements so that a
-- blocker or a stale checkout cannot silently disappear from a batch.
collect :: Member RecipeCheck effects => CheckActor -> Eff effects ()
collect lead = void $ turn lead $ T.unlines
  [ "observed <- awaitCandidates (candidateAdmissions batch)"
  , "let submitted row = case row of"
  , "      CandidateResponseReceived t _ r | Produced c <- responseValue r"
  , "        , candidateCommit c /= taskSource t"
  , "        , Right checked <- reviewCandidateAtSubmission c (responseWorktree r) -> Just (t, checked)"
  , "      _ -> Nothing"
  , "let proposals = case observed of"
  , "      CandidateObservationReady rows -> traverse submitted rows"
  , "      CandidateObservationFailed _ -> Nothing"
  ]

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
  collect lead
  assertCell lead "a partial batch cannot pass as a complete set" "proposals == Nothing"
  assertCell lead "the successful submission survives a refusal, cancellation and blocker" $ T.unlines
    [ "case observed of"
    , "  CandidateObservationReady [CandidateResponseReceived _ _ ok, CandidateSpawnNotAdmitted {}, CandidateResponseUnavailable {}, CandidateResponseReceived _ _ issue] -> case (responseValue ok, responseValue issue) of"
    , "    (Produced candidate, Blocked \"Need a decision\" []) -> candidate == Candidate " <> gitOidLiteral tip <> " [\"local\"] [\"joined\"] && reviewCandidateAtSubmission candidate (responseWorktree ok) == Right candidate"
    , "    _ -> False"
    , "  _ -> False"
    ]
  unchanged <- git lead ["rev-parse", "HEAD"]
  check "the candidate belongs to its own checkout" (unchanged == base && tip /= base)

-- Submit in reverse task order. Match workers by their assignment labels,
-- then check the independent Git objects against the task-ordered replies.
joined :: Member RecipeCheck effects => Eff effects ()
joined = do
  lead <- root
  base <- git lead ["rev-parse", "HEAD"]
  let files = ["one.txt", "two.txt", "three.txt", "four.txt", "five.txt", "six.txt"]
  void $ turn lead $ T.unlines
    [ "import Project.Forks"
    , "import qualified Tidepool.Actors.Exomonad as A"
    , "let base = " <> gitOidLiteral base
    , "let job (path, goal) = task path goal [path] \"Commit only the assigned file and respond with its candidate.\" base"
    , "let jobs = map job [" <> T.intercalate ", " ["(" <> literal f <> ", " <> literal ("Write " <> f) <> ")" | f <- files] <> "]"
    ]
  void $ turn lead "Right batch <- forkTasks currentModel jobs"
  assertCell lead "the lead released the checkpoint and all six requests were admitted" $ T.unlines
    [ "case candidateCheckpointRelease batch of"
    , "  Right () -> [t | CandidateRequested t _ _ _ <- candidateAdmissions batch] == jobs"
    , "  Left _ -> False"
    ]
  workers <- replicateM (length files) activation
  void $ turn lead "Right checkouts <- A.listWorktrees"
  commits <- forM (reverse files) $ \file -> do
    let worker = case [checkActor w | w <- workers, checkLabel w == file] of
          [actor] -> actor
          _ -> error ("missing or duplicate worker for " ++ T.unpack file)
    tip <- checkpoint worker file (file <> "\n") ("Write " <> file)
    void $ turn worker $ T.unlines
      [ "import Project.Forks"
      , "Right result <- candidateHere [] [\"joined checks\"]"
      , "respond (Produced result)"
      ]
    parents <- git lead ["rev-list", "--parents", "-1", tip]
    changed <- git lead ["diff", "--name-only", base, tip]
    check ("one child commit for " <> file) (T.words parents == [tip, base] && changed == file)
    pure tip
  collect lead
  -- Compare the pre-submission registry with independent response receipts.
  assertCell lead "every response came from a distinct finalized checkout" $ T.unlines
    [ "case observed of"
    , "  CandidateObservationReady rows ->"
    , "    let issued = [A.treeId (A.summaryReceipt w) | w <- checkouts, A.present w, A.summaryStatus w == A.WorktreeFinalized]"
    , "        used = [A.treeId r | CandidateResponseReceived _ _ reply <- rows, A.WorktreeObserved r _ _ <- [responseWorktree reply]]"
    , "        unique xs x = length (filter (== x) xs) == 1"
    , "    in length used == length jobs && length issued == length jobs && all (unique used) used && all (unique issued) used"
    , "  _ -> False"
    ]
  let tips = reverse commits
  assertCell lead "every proposal belongs to the assigned task and exact commit" $ T.unlines
    [ "case proposals of"
    , "  Just ps -> map fst ps == jobs && map (candidateCommit . snd) ps == [" <> T.intercalate ", " (map gitOidLiteral tips) <> "]"
    , "  Nothing -> False"
    ]
  void $ git lead (["-c", "commit.gpgsign=false", "merge", "--no-ff", "--no-edit"] ++ tips)
  parents <- git lead ["show", "-s", "--format=%P", "HEAD"]
  check "octopus parents match the approved commits" (T.words parents == base : tips)
  merged <- git lead ["diff", "--name-only", base, "HEAD"]
  check "no extra paths were merged" (length (T.lines merged) == length files)
  mapM_ (\(file, tip) -> do
    submitted <- git lead ["ls-tree", tip, "--", file]
    actual <- git lead ["ls-tree", "HEAD", "--", file]
    check ("exact merged entry for " <> file) (not (T.null submitted) && actual == submitted)) (zip files tips)
