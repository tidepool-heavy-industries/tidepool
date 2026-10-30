{-# LANGUAGE DataKinds #-}
{-# LANGUAGE TypeApplications #-}

import qualified Tidepool.Agent.Contract as A
import Tidepool.Effects.Core (Commands)
import Tidepool.Actors.Exomonad

Right workerAgent <- spawnSubagent (FreshCtx "Return the requested value and increment function.")
  (ForkWorktree currentCheckout)
  ((defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @'[Replies, Commands, BoundWorktree]))
    { spawnLabel = Just "worker", spawnLifetime = ActorOwned })
Right worker <- request @((Text, [Int]), Int -> Int) workerAgent ("custody" :: Text)
  (defaultRequestOptions { requestLabel = Just "worker", requestReporting = NotifyOwner })
