import qualified Tidepool.Aeson.Value as J
let reference = __RESULT_REFERENCE__
whole <- inspectResult reference
missing <- inspectResult (reference { resultCall = "absent-call" })
foreign <- inspectResult (reference { resultActor = "/foreign" })
display (case (whole, missing, foreign) of
  (Right value, Left ResultMissing, Left ResultUnauthorized) -> J.encodeValue value
  _ -> "inspection failed")
