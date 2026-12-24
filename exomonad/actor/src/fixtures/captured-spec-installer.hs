{-# LANGUAGE DataKinds #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeApplications #-}
{-# LANGUAGE TypeOperators #-}
module CapturedSpecInstaller
  ( installer
  , changedInstaller
  , applicationInstaller
  , duplicateReceiverInstaller
  ) where

import Control.Monad.Freer (Eff)
import Data.Text (Text)
import GHC.Generics (Generic)
import Tidepool.Agent.Contract
import qualified Tidepool.Actors.Internal.Agent as Agents
import Tidepool.Effects.Core (AgentTools)

data Tools mode = Tools
  { probe :: mode :- RawCall Text
  , lastProbe :: mode :- RawCall Text
  }
  deriving Generic

installer :: Text -> Int -> Eff (AgentTools ': ContextOrderedEffects '[]) ()
installer captured _ = installSpec @'[] defaultSpec
  { specTools = Tools
      { probe = presentWith id $ rawTool "captured notebook value" $ \_ -> pure captured
      , lastProbe = presentWith id $ rawTool "last captured notebook value" $ \_ -> pure captured
      }
  , initialContext = Just $ \_ -> pure (contextSection "captured initializer" Nothing captured)
  , afterTurn = Just $ \turn -> case turnDisposition turn of
      Continuing | completedTurnId turn == captured -> pure ()
      _ -> error "turn did not match captured installer"
  }

data ChangedTools mode = ChangedTools
  { differentProbe :: mode :- RawCall Text
  }
  deriving Generic

changedInstaller :: Text -> Int -> Eff (AgentTools ': ContextOrderedEffects '[]) ()
changedInstaller captured _ = installSpec @'[] defaultSpec
  { specTools = ChangedTools
      { differentProbe = presentWith id $ rawTool "changed tool" $ \_ -> pure captured
      }
  }

applicationInstaller :: Text -> Int -> Eff (AgentTools ': ContextOrderedEffects '[]) ()
applicationInstaller captured index = do
  installer captured index
  Agents.installRequestReceiver

duplicateReceiverInstaller :: Text -> Int -> Eff (AgentTools ': ContextOrderedEffects '[]) ()
duplicateReceiverInstaller captured index = do
  installer captured index
  Agents.installRequestReceiver
  Agents.installRequestReceiver
