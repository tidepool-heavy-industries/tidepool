module TwoBootB where
import {-# SOURCE #-} qualified TwoBootA as A

data B = B Bool

bValue :: B
bValue = B True

bPayload :: B -> Bool
bPayload (B value) = value

{-# NOINLINE fromA #-}
fromA :: A.A -> Int
fromA = A.aPayload

__result :: Bool
__result = fromA A.aValue == 41 && bPayload bValue
