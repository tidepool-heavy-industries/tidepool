{-# LANGUAGE TypeFamilies #-}
module InitialFamilySupport where

type family InitialFamily a
type instance InitialFamily Int = Bool

initialValue :: Int
initialValue = 41
