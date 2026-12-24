import qualified Tidepool.Effects.Authored as Files
import qualified Tidepool.Form as F
privateBeforeCrash <- pure (case coldAnswer of RecoveryBox value -> value)
privateReply <- do
  Right () <- Files.appendFile ".exomonad/state/interrupted-effect" (if privateBeforeCrash == 42 then "x" else "!")
  F.askUser (F.textInput "Interrupted notebook" Nothing)
