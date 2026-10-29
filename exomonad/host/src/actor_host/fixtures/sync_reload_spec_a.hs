{-# LANGUAGE DuplicateRecordFields #-}
{-# LANGUAGE DataKinds #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeOperators #-}
module AgentSpec (agentSpec) where
import Control.Monad.Freer (Members)
import GHC.Generics (Generic)
import Tidepool.Agent.Contract
import Tidepool.Effects.Core (FsRead, FsWrite)
import Persona.Spec (PersonaEffects)
import qualified Persona.Orientation as Orientation

data WorkshopTools mode = WorkshopTools
  { haskell :: mode :- Sync (HaskellCell PersonaEffects)
  , applyDraft :: mode :- Sync (Call ReloadInput (Either ReloadError ReloadOutcome))
  } deriving (Generic)
agentSpec :: (Subset PersonaEffects (ContextOrderedEffects effects), Members '[FsRead, FsWrite] effects)
  => AgentSpec WorkshopTools effects
agentSpec = defaultSpec
  { specTools = WorkshopTools
      { haskell = haskellTool "Run the workshop notebook."
      , applyDraft = standardReload
      }
  , initialContext = Just Orientation.startup
  }
