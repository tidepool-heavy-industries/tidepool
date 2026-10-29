import qualified Tidepool.Aeson.Value as OriginalJson
import qualified Tidepool.Aeson as Aeson
import Tidepool.Worktree (DirtySummary)
jobSummaryProof :: Maybe DirtySummary
jobSummaryProof = Aeson.decode "{\"staged\":[],\"unstaged\":[],\"untracked\":[],\"ignoredExcluded\":0}"
jobProof <- case ({first}, {second}) of
  (OriginalJson.String a, OriginalJson.String b) ->
    case jobSummaryProof of
      Just _ | a == "job one" && b == "job two" && jobFirstProof == 41 -> pure (42 :: Int)
      _ -> error "wrong retained JSON payload or JSON parser"
