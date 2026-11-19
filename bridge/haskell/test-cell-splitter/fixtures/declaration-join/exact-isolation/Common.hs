{-# LANGUAGE PatternSynonyms, FunctionalDependencies, MultiParamTypeClasses, TypeFamilies, TypeFamilyDependencies #-}
module Common (C(..), runHidden, oldBool, D(..), F, J, A(..), Hidden(..), pattern HiddenView) where
class C a where
  c, otherC :: a -> Int
  c _ = 0
  otherC x = privateOtherDefault (c x)
  {-# NOINLINE otherC #-}
privateOtherDefault :: Int -> Int
privateOtherDefault n = n + 1
{-# NOINLINE privateOtherDefault #-}
runHidden :: C a => a -> Int
runHidden value = otherC value
{-# NOINLINE runHidden #-}
instance C Bool where c _ = 19
oldBool :: Int
oldBool = c True
class D a b | a -> b where d :: a -> b
type family F a
type family J a = result | result -> a
class A a where
  type Associated a
  data AssociatedData a
instance A Bool where
  type Associated Bool = Int
  data AssociatedData Bool = BoolData Int
data Hidden = Hidden { hiddenField :: !Int }
pattern HiddenView :: Int -> Hidden
pattern HiddenView n = Hidden n
