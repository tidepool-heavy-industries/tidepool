{-# LANGUAGE DataKinds #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeOperators #-}
module AgentSpec (agentSpec) where

import Control.Monad.Freer (Members)
import Data.Text (Text)
import GHC.Generics (Generic)
import Tidepool.Agent.Contract
import Tidepool.Effects.Core (FsRead, FsWrite)
import qualified Tidepool.Effects.Authored as Files
import qualified Persona.Orientation as Orientation

data ReloadTools mode = ReloadTools
  { applyDraft :: mode :- Sync (Call ReloadInput (Either ReloadError ReloadOutcome))
  , probe :: mode :- Call ReloadInput Text
  , failProbe :: mode :- Call ReloadInput Text
  } deriving (Generic)

agentSpec :: Members '[FsRead, FsWrite] effects => AgentSpec ReloadTools effects
agentSpec = defaultSpec
  { specTools = ReloadTools
      { applyDraft = standardReload
      , probe = presentWith id (tool "Return a retained result." (const (pure "kept")))
      , failProbe = presentWith id (tool "Return before a failing hook." (const (pure "kept")))
      }
  , initialContext = Just Orientation.startup
  , afterTurn = Just (\_ -> do
      Files.writeFile ".exomonad/state/last-turn.txt" "HOOK_GENERATION" >>= either (error . show) pure)
  , afterTool = Just (\call _ -> do
      before <- Files.readFile ".exomonad/state/reload-hook-entries.txt" >>= either (error . show) pure
      Files.writeFile ".exomonad/state/reload-hook-entries.txt"
        (before <> "HOOK_GENERATION:" <> toolCallName call <> "\n") >>= either (error . show) pure
      if toolCallName call == "fail_probe"
        then error "actual hook failure"
        else pure (Annotated "HOOK_GENERATION hook"))
  }
