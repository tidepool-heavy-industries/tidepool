{-# LANGUAGE TypeFamilies, GADTs, StandaloneDeriving #-}
data LocalBox where
  LocalBox :: { localNumber :: Int } -> LocalBox
deriving instance Eq LocalBox
deriving instance Show LocalBox
class LocalClass a where
  localValue :: a -> Int
instance LocalClass LocalBox where
  localValue = localNumber
type family LocalClosed (flag :: Bool) where
  LocalClosed 'True = LocalBox
type family LocalPayload (flag :: Bool)
type instance LocalPayload 'True = LocalClosed 'True
makeLocal :: Int -> LocalPayload 'True
makeLocal = LocalBox
historical :: Int
historical = 40
historical <- pure (41 :: Int)
local <- pure (makeLocal (historical + priorNumber (PriorNominal 0 :: PriorPayload Int)) :: LocalBox)
if localValue local == 41 && {{DECLARATION_MODULE}}.historical == 40 && local == LocalBox historical && P.show local == "LocalBox {localNumber = 41}"
  then pure ()
  else error "unexpected local declaration or materialized winner"
