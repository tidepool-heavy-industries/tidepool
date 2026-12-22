{-# LANGUAGE FlexibleInstances, TypeFamilies #-}
module MetadataHiddenFamily where

import GHC.Exts (IsList(..))
import Data.Text () -- Also retain the package equation Item Text = Char.

instance IsList (Maybe Int) where
  type Item (Maybe Int) = Bool
  fromList _ = Nothing
  toList _ = []
