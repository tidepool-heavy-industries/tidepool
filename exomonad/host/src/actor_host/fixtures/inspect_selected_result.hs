import qualified Tidepool.Aeson.Value as J
let reference = __RESULT_REFERENCE__
whole <- inspectResult reference
missing <- inspectResult (reference { resultCall = "absent-call" })
foreignResult <- inspectResult (reference { resultActor = "/foreign" })
display (case (whole, missing, foreignResult) of
  (Right value, Left ResultMissing, Left ResultUnauthorized) -> J.encodeValue value
  _ -> "inspection failed")
