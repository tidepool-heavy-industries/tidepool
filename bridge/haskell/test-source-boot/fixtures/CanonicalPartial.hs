{-# LANGUAGE TypeFamilies #-}
module CanonicalPartial (partial, CanonicalClass(..), CanonicalFamily, familyValue) where

class CanonicalClass a where
  canonicalMethod :: a -> Int

instance CanonicalClass Int where
  canonicalMethod value = value * 2

type family CanonicalFamily a where
  CanonicalFamily Int = Int

familyValue :: CanonicalFamily Int
familyValue = 21

{-# NOINLINE partial #-}
partial :: Maybe Int -> Int
partial (Just value) = value
