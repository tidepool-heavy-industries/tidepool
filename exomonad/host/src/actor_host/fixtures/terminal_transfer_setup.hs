import Tidepool.Agent.Reply (Replies, retainRequest)
import Tidepool.Effects.Core (WorkerLifetime(..))
import qualified Tidepool.Actors.Spawn as Spawn
import qualified Tidepool.Agent.Contract as Contract
import qualified Exomonad.Models as Models
nativeAdmission <- Spawn.spawnSubagent
  (Spawn.FreshCtx "Native request receiver fixture") Spawn.SameDir
  ((Spawn.defaultSpawnOptions Models.primaryModel (Contract.defaultConcurrentWorkbenchSpec @'[Replies]))
    { Spawn.spawnLabel = Just "terminal-transfer-target" })
nativeAgent <- case nativeAdmission of
  Left failure -> error (tshow failure)
  Right agent -> pure agent
pure True
