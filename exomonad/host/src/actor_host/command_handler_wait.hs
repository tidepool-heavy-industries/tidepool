import GHC.Generics (Generic)
import qualified Tidepool.Effects.Row as Row
import qualified Tidepool.Effects.Core as Core
import Tidepool.Agent.Watch (Watches)
job <- Cmd.start [bash|printf handler|]
Cmd.detach job
data CommandHandler mode = CommandHandler { saved :: mode :- State (), done :: mode :- Event Cmd.CommandResult, execute :: mode :- Call () (R.Reply Cmd.RunResult) } deriving Generic
let commandHandler = R.definition "command-handler" (Actor.Selected (Row.knownEffects @'[Core.Commands, Watches])) CommandHandler { saved = (), done = R.on (Cmd.completion job) (\_ -> pure ()), execute = \() -> Cmd.await job }
handler <- R.start commandHandler
