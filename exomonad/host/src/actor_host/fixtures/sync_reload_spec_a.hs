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
import Tidepool.Model (OpenAI, SpawnAgent)
import Persona.Spec (PersonaEffects)
import qualified Persona.Orientation as Orientation

type WorkshopEffects = SpawnAgent OpenAI ': PersonaEffects

data WorkshopTools mode = WorkshopTools
  { haskell :: mode :- Sync (HaskellCell WorkshopEffects)
  , applyDraft :: mode :- Sync (Call ReloadInput (Either ReloadError ReloadOutcome))
  } deriving (Generic)
agentSpec :: (Subset WorkshopEffects (ContextOrderedEffects effects), Members '[FsRead, FsWrite] effects)
  => AgentSpec WorkshopTools effects
agentSpec = defaultSpec
  { specTools = WorkshopTools
      { haskell = haskellTool "Run the workshop notebook."
      , applyDraft = standardReload
      }
  , initialContext = Just Orientation.startup
  }
