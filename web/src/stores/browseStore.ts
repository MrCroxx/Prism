import { create } from "zustand";

interface BrowseState {
  searchQuery: string;
  mobileSearchOpen: boolean;
  setSearchQuery: (q: string) => void;
  setMobileSearchOpen: (open: boolean) => void;
}

export const useBrowseStore = create<BrowseState>((set) => ({
  searchQuery: "",
  mobileSearchOpen: false,
  setSearchQuery: (searchQuery) => set({ searchQuery }),
  setMobileSearchOpen: (mobileSearchOpen) => set({ mobileSearchOpen }),
}));
