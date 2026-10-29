{-# LANGUAGE DeriveAnyClass #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeOperators #-}
module AgentSpec (agentSpec) where

import Control.Monad.Freer (Eff)
import GHC.Generics (Generic)
import Tidepool.Aeson.FromJSON (FromJSON)
import Tidepool.Agent.Contract

data Probe = Probe { number :: Int }
  deriving (Generic, FromJSON, JsonSchema)

data ReloadTools mode = ReloadTools
  { probe :: mode :- Call Probe Int
  , reloadSpec :: mode :- Sync (Call ReloadInput (Either ReloadError ReloadOutcome))
  }
  deriving (Generic)

agentSpec :: AgentSpec ReloadTools effects
agentSpec = defaultSpec
  { specTools = ReloadTools
      { probe = presentWith presentJson $ tool "Add the installed offset." answer
      , reloadSpec = standardReload }
  }

offset :: Int
offset = 2

answer :: Probe -> Eff effects Int
answer (Probe value) = pure (value + offset)
