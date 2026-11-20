{-# LANGUAGE DataKinds #-}
{-# LANGUAGE TypeApplications #-}

import qualified Tidepool.Agent.Contract as A
import Tidepool.Effects.Core (Commands, Console)
import Tidepool.Actors.Exomonad

Right seed <- checkpoint currentModel "embedded parent checkpoint before later failure"
let workerSpec = A.defaultWorkbenchSpec @'[Replies, Commands, Console, BoundWorktree]
Right alpha <- spawnSubagent (ForkCtx seed) (ForkWorktree projectHead)
  ((defaultSpawnOptions currentModel workerSpec) { spawnLabel = Just "checkpoint-alpha", spawnLifetime = ActorOwned })
Right beta <- spawnSubagent (ForkCtx seed) (ForkWorktree projectHead)
  ((defaultSpawnOptions currentModel workerSpec) { spawnLabel = Just "checkpoint-beta", spawnLifetime = ActorOwned })
Right alphaRequest <- request @Int alpha ("read the captured Haskell context" :: Text)
  (defaultRequestOptions { requestLabel = Just "checkpoint-alpha" })
Right betaRequest <- request @Int beta ("read the captured Haskell context" :: Text)
  (defaultRequestOptions { requestLabel = Just "checkpoint-beta" })
replies <- watch (Just "later-failure-captured-replies")
  ((,) <$> settlement alphaRequest <*> settlement betaRequest)
Right () <- releaseCheckpoint seed
display True
