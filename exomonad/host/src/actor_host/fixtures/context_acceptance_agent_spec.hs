{-# LANGUAGE ConstraintKinds #-}
{-# LANGUAGE DataKinds #-}
{-# LANGUAGE DeriveAnyClass #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE DerivingStrategies #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TypeApplications #-}
{-# LANGUAGE TypeOperators #-}
module AgentSpec (agentSpec) where

import Control.Monad.Freer (Eff)
import Data.Text (Text)
import qualified Data.Text as T
import GHC.Generics (Generic)
import Tidepool.Aeson.FromJSON (FromJSON)
import Tidepool.Agent.Contract
  ( AgentSpec (..), ConcurrentEffects, Call, HaskellCell, KnownToolEffects
  , JsonSchema, Subset, Sync, ContextOrderedEffects, (:-), defaultSpec, haskellTool
  , presentWith, syncTool )
import qualified Tidepool.Agent.Contract as A
import qualified Tidepool.Agent.Context as C

newtype CurateArgs = CurateArgs { proceed :: Bool }
  deriving stock Generic
  deriving anyclass (FromJSON, JsonSchema)

data ContextTools effects mode = ContextTools
  { haskell :: mode :- HaskellCell effects
  , haskellSync :: mode :- Sync (HaskellCell (ContextOrderedEffects effects))
  , curate :: mode :- Sync (Call CurateArgs Text)
  }
  deriving Generic

agentSpec
  :: forall effects.
     ( KnownToolEffects effects, ConcurrentEffects effects
     , Subset effects (ContextOrderedEffects effects)
     )
  => AgentSpec (ContextTools effects) effects
agentSpec = defaultSpec
  { specTools = ContextTools
      { haskell = A.haskell (A.haskellTools @effects)
      , haskellSync = haskellTool "Edit this actor's context before the next inference."
      , curate = presentWith id $ syncTool "Curate this actor's context and select its next model." curateContext
      }
  }

curateContext :: CurateArgs -> Eff (ContextOrderedEffects effects) Text
curateContext _ = do
  current <- C.getContext
  C.ContextStaged _ <- C.stageContext (C.contextPatch
    [C.replaceText target updated | target <- C.textTargets current,
      let updated = T.replace "parent-original" "compiled-handler-curated" (C.targetText target),
      updated /= C.targetText target])
  C.setNextModel (C.CustomModel C.OpenAIPlan "executor")
  C.setNextReasoning (C.OpenAIReasoning C.OpenAIHigh)
  pure "compiled-handler-committed"
