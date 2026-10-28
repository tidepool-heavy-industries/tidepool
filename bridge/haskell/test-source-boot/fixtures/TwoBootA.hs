module TwoBootA where
import {-# SOURCE #-} qualified TwoBootB as B

data A = A Int

aValue :: A
aValue = A 41

aPayload :: A -> Int
aPayload (A value) = value

{-# NOINLINE fromB #-}
fromB :: B.B -> Bool
fromB = B.bPayload

__result :: Int
__result = if fromB B.bValue then aPayload aValue else 0
