import qualified Tidepool.Aeson.Value as OriginalJson
jobFirstProof <- case {first} of
  OriginalJson.String value ->
    if value == "job one"
      then pure (41 :: Int)
      else error "wrong first JSON payload"
data UnrelatedJobPublication = UnrelatedJobPublication
jobPublication <- pure (17 :: Int)
