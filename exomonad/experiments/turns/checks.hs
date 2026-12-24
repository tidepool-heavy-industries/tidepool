import qualified TurnEvents as Events
import qualified Jev.Operators as J
import qualified Jev.Recording as Recording
import qualified Tidepool.Aeson.Value as Json
import Data.Text (Text)

let message = Json.object ["assistant" Json..= Json.String "I ran the parser tests. All three passed."]
let sample = Json.object ["items" Json..= [message], "more_items" Json..= False]
Right ready <- pure (J.prepareQuery J.jevLatest (Events.query sample))
[onlyGroup] <- pure (J.queryGroups ready)
observed <- J.executeQuery ready
let records = J.recordings observed
Right archive <- pure (Json.eitherDecodeValue (Recording.encodeArchive (Recording.recordingArchive records)))
let matches = case J.result observed of
      Right scores -> Events.replay sample archive == Right scores
      Left _ -> False
let refused plan = case J.prepareQuery J.jevLatest plan of
      Right prepared -> case J.result (J.replayQuery prepared records) of
        Left (J.ReplayFailed (J.ChangedRequest 0)) -> True
        _ -> False
      Left _ -> False
let changedQuestions = Events.query sample <* J.question (J.rawState sample) #extra (J.noul "Was a file renamed?")
let checks =
      [ ("ten_questions", length (concatMap J.occurrenceQuestions (J.groupOccurrences onlyGroup)) == 10)
      , ("one_record", length records == 1)
      , ("exact_replay", matches)
      , ("changed_input", refused (Events.query (Json.String "Changed evidence")))
      , ("changed_questions", refused changedQuestions)
      ] :: [(Text, Bool)]
display checks
True <- pure (all snd checks)
