{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
module Project.EpochStartupChecks (installedOriginalEpoch, interruptedPredicate) where

import Control.Monad (void)
import Control.Monad.Freer (Eff, Member)
import Tidepool.Check

startWorker :: Member RecipeCheck effects => Eff effects (CheckActor, CheckActor)
startWorker = do
  owner <- root
  void $ turn owner
    "import Data.Text (Text)\nimport Tidepool.Actors.Exomonad\nimport Project.Work (workspaceAgentSpec)\nRight worker <- spawnSubagent (FreshCtx \"Answer the typed request.\") SameDir (defaultSpawnOptions currentModel workspaceAgentSpec)"
  void $ turn owner
    "Right pending <- request @Text worker (\"epoch request\" :: Text) defaultRequestOptions"
  worker <- activation
  void $ turn (checkActor worker) "import Data.Text (Text)"
  pure (owner, checkActor worker)

installedOriginalEpoch :: Member RecipeCheck effects => Eff effects ()
installedOriginalEpoch = do
  (owner, worker) <- startWorker
  assertCell worker
    "the installed notebook receives after source bootstrap publication"
    "(sessionInput :: Text) == \"epoch request\""
  void $ turn worker "respond (\"epoch reply\" :: Text)"
  void $ turn owner "Right reply <- await (result pending)"
  assertCell owner "the exact typed request returns its worker reply"
    "reply == \"epoch reply\""

interruptedPredicate :: Member RecipeCheck effects => Eff effects ()
interruptedPredicate = do
  (_, worker) <- startWorker
  awaitCell worker "interrupted observation"
    "respond (\"epoch reply\" :: Text) >> pure False"
