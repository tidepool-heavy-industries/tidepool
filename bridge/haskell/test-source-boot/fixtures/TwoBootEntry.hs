module TwoBootEntry where
import qualified TwoBootA as A
import qualified TwoBootB as B

__result :: (Int, Bool)
__result = (A.aPayload A.aValue, B.bPayload B.bValue)
